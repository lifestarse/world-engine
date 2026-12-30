//! Locomotion (s06 3.6, locomotion.py) and carry/drag plans (s06 3.7, carry.py).

use crate::exertion::{met_of_speed, ROUND_S};
use crate::params::BodyParams;
use crate::swim::SWIM_EFF;
use crate::util::interp;
use serde::{Deserialize, Serialize};
use we_contracts::body::{BodyEnv, DragPlan};
use we_contracts::scales::Surface;
use we_core::math;

/// Ground surfaces used by terrain tables (shared Surface enum of the space subsystem, 8.11).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ground {
    Paved,
    Road,
    Floor,
    Dirt,
    Grass,
    WetGrass,
    LightBrush,
    HeavyBrush,
    Swamp,
    Sand,
    Mud,
    Snow,
    DeepSnow,
    Ice,
    WetIce,
    Rocks,
    WetRocks,
    Riverbed,
}

impl Ground {
    /// Terrain factor eta (Soule & Goldman 1972; snow/mud/rocks/riverbed owner body.eta_snow_mud).
    pub fn eta(self) -> f64 {
        use Ground::*;
        match self {
            Paved | Road | Floor | Ice | WetIce => 1.0,
            Dirt | Grass | WetGrass => 1.1,
            LightBrush => 1.2,
            HeavyBrush => 1.5,
            Swamp | Mud => 1.8,
            Sand => 2.1,
            Snow => 1.6,
            DeepSnow => 2.5,
            Rocks | WetRocks => 1.3,
            Riverbed => 1.5,
        }
    }
    /// Available friction (owner; Gao & Abeysekera 2004, Ergonomics 47:573). // [unverified]
    pub fn cof(self) -> f64 {
        use Ground::*;
        match self {
            Paved | Road => 0.6,
            Floor | Dirt | Sand => 0.5,
            Grass => 0.35,
            WetGrass | Snow | WetRocks => 0.25,
            Mud | Swamp => 0.2,
            DeepSnow | Riverbed => 0.3,
            Ice => 0.1,
            WetIce => 0.05,
            Rocks => 0.45,
            LightBrush | HeavyBrush => 0.45,
        }
    }
    /// Drag friction of a clothed body (owner body.drag_mu; default 0.5).
    pub fn drag_mu(self) -> f64 {
        use Ground::*;
        match self {
            Paved | Road | Rocks | WetRocks => 0.6,
            Floor | Mud => 0.4,
            Dirt => 0.55,
            Grass => 0.45,
            WetGrass => 0.35,
            Snow | DeepSnow => 0.15,
            Ice => 0.05,
            WetIce => 0.03,
            Sand => 0.65,
            Riverbed | Swamp => 0.5,
            LightBrush | HeavyBrush => 0.5,
        }
    }
    pub fn is_ice(self) -> bool {
        matches!(self, Ground::Ice | Ground::WetIce)
    }
}

/// The contract's five surfaces on the finer terrain table. Dry ground is `Dirt`, the ground of
/// `MoveEnv::default`; shallow water runs over a riverbed (its depth is `MoveEnv.depth_m`).
impl From<Surface> for Ground {
    fn from(s: Surface) -> Ground {
        match s {
            Surface::Dry => Ground::Dirt,
            Surface::Mud => Ground::Mud,
            Surface::Snow => Ground::Snow,
            Surface::Ice => Ground::Ice,
            Surface::ShallowWater => Ground::Riverbed,
        }
    }
}

/// Gait.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gait {
    Walk,
    Run,
    Sprint,
}

/// Walking speed by age (Bohannon & Andrews 2011, Physiotherapy 97:182; child points [unverified]).
pub const WALK_MS: [(f64, f64); 11] = [
    (3.0, 0.9),
    (6.0, 1.1),
    (10.0, 1.2),
    (16.0, 1.3),
    (20.0, 1.35),
    (30.0, 1.43),
    (50.0, 1.40),
    (60.0, 1.30),
    (70.0, 1.20),
    (80.0, 0.96),
    (90.0, 0.8),
];
/// Crawl speed share when lying (kernel PRONE_SPEED_SHARE).
pub const CRAWL_SHARE: f64 = we_checks::combat::PRONE_SPEED_SHARE;
/// Reference unloaded walking speed of the load model, m/s.
pub const LOAD_V0: f64 = 1.35;
/// Step length share of height.
pub const STEP_SHARE: f64 = 0.415;
/// Wading drag coefficient.
pub const WADE_CD: f64 = 1.0;

/// Everything locomotion needs to know about a mover (built from the body's capability pipeline).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoverView {
    pub age: f64,
    pub height_m: f64,
    pub mass_kg: f64,
    /// caps.speed now, without the effort factor (`effort_speed` holds it).
    pub speed_cap: f64,
    /// caps.speed of the same body healthy.
    pub healthy_speed_cap: f64,
    /// Effort multiplier on speed (W'), applied once by `speed_ms`, `swim_speed` and the drag power.
    pub effort_speed: f64,
    pub lying: bool,
    pub agility: f64,
    pub strength: f64,
    /// 0..100.
    pub swim_skill: f64,
    /// Carried load as share of body mass.
    pub load_frac: f64,
    /// \[NEW\] Speed of the species as a share of the human one, applied once by `sprint_ms`, the walk of `speed_ms` and
    /// `swim_speed`.
    pub pace: f64,
}

impl MoverView {
    /// A light carrier view: a healthy, unloaded adult on land of the given age, height and mass, with mean
    /// agility and strength and no swim skill (for callers that know only those three numbers).
    pub fn light(age: f64, height_m: f64, mass_kg: f64) -> MoverView {
        MoverView {
            age,
            height_m,
            mass_kg,
            speed_cap: 1.0,
            healthy_speed_cap: 1.0,
            effort_speed: 1.0,
            lying: false,
            agility: 1.0,
            strength: 1.0,
            swim_skill: 0.0,
            load_frac: 0.0,
            pace: 1.0,
        }
    }
}

/// The ground and light around a mover.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveEnv {
    /// Rise/run, uphill positive.
    pub slope: f64,
    pub ground: Ground,
    /// Water depth, m (0 = dry).
    pub depth_m: f64,
    pub lux: Option<f64>,
    /// Extra load carried, kg (on top of load_frac).
    pub load_kg: f64,
}

impl Default for MoveEnv {
    fn default() -> Self {
        MoveEnv {
            slope: 0.0,
            ground: Ground::Dirt,
            depth_m: 0.0,
            lux: None,
            load_kg: 0.0,
        }
    }
}

impl MoveEnv {
    /// The ground and light of a body environment. No extra load: what the mover carries belongs in its
    /// `MoverView.load_frac` (`Body::mover_view`), and `speed_ms` adds `load_kg` on top of that. A load
    /// the mover's view does not count is written `MoveEnv { load_kg, ..MoveEnv::from_body_env(env) }`.
    ///
    /// `BodyEnv.slope_deg` is the unsigned inclination of the ground (0..90), so the slope is taken as
    /// uphill (positive rise/run). A caller that knows the mover's heading overrides it:
    /// `MoveEnv { slope: signed, ..MoveEnv::from_body_env(env) }`. At 90 degrees the tangent is huge but
    /// finite and the walking speed is 0.
    ///
    /// Unknown inputs: no surface = the ground of `MoveEnv::default`, no slope = level, no depth = no
    /// water (as `Body::step` reads it), no lux = still unknown (`None`, no darkness factor).
    pub fn from_body_env(env: &BodyEnv) -> MoveEnv {
        MoveEnv {
            slope: env.slope_deg.map_or(0.0, |d| math::tan(d.to_radians())),
            ground: env.surface.map_or(MoveEnv::default().ground, Ground::from),
            depth_m: env.depth_m.unwrap_or(0.0),
            lux: env.lux,
            load_kg: 0.0,
        }
    }

    /// The same place inside a building: dry ground there is a floor (s06 3.6 TERRAIN_ETA 1.0), not the
    /// earth (1.1) that `Surface::Dry` means in the open. A muddy, snowy, icy or wet surface stays.
    pub fn on_floor(self) -> MoveEnv {
        let ground = if self.ground == Ground::Dirt {
            Ground::Floor
        } else {
            self.ground
        };
        MoveEnv { ground, ..self }
    }
}

/// Tobler 1993: exp(-3.5 (|slope + 0.05| - 0.05)).
pub fn tobler_factor(slope: f64) -> f64 {
    math::exp(-3.5 * ((slope + 0.05).abs() - 0.05))
}

/// Pandolf, Givoni, Goldman 1977 (J Appl Physiol 43:577), W.
pub fn pandolf_w(w: f64, l: f64, v: f64, grade_pct: f64, eta: f64) -> f64 {
    let ratio = if w > 0.0 { l / w } else { 0.0 };
    1.5 * w + 2.0 * (w + l) * ratio * ratio + eta * (w + l) * (1.5 * v * v + 0.35 * v * grade_pct)
}

/// \[NEW\] MET of a walk at 'v' m/s with so many kg on him, from that of the same walk without them ('met'): in the ratio
/// of the powers of Pandolf.
pub fn laden_met(met: f64, body_kg: f64, load_kg: f64, v: f64) -> f64 {
    let bare = pandolf_w(body_kg, 0.0, v, 0.0, 1.0);
    if !(bare > 0.0 && load_kg > 0.0) {
        return met;
    }
    met * pandolf_w(body_kg, load_kg, v, 0.0, 1.0) / bare
}

/// load_speed_factor(W, L, eta, v0 = 1.35).
pub fn load_speed_factor(w: f64, l: f64, eta: f64, p: &BodyParams) -> f64 {
    let target = pandolf_w(w, 0.0, LOAD_V0, 0.0, 1.0);
    if pandolf_w(w, l, 0.0, 0.0, eta) >= target {
        return p.cfg.load_floor;
    }
    if pandolf_w(w, l, LOAD_V0, 0.0, eta) <= target {
        return 1.0;
    }
    let (mut lo, mut hi) = (0.0, LOAD_V0);
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if pandolf_w(w, l, mid, 0.0, eta) > target {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    (0.5 * (lo + hi) / LOAD_V0).max(p.cfg.load_floor)
}

/// Darkness speed factor (owner): lux < 1 -> 0.45, < 10 -> 0.75, else 1; None -> 1.
pub fn dark_factor(lux: Option<f64>) -> f64 {
    match lux {
        None => 1.0,
        Some(l) if l < 1.0 => 0.45,
        Some(l) if l < 10.0 => 0.75,
        Some(_) => 1.0,
    }
}

/// Mechanical power at a MET, W.
pub fn mech_power_w(met: f64, kg: f64, eff: f64) -> f64 {
    (met - 1.0).max(0.0) * 3.5 * kg / 1000.0 * 20.9 * 1000.0 / 60.0 * eff
}

/// wade_speed(depth, met) = (P / (0.5 rho Cd A))^(1/3), A = width H min(depth, H).
pub fn wade_speed(height_m: f64, mass_kg: f64, depth: f64, met: f64, p: &BodyParams) -> f64 {
    let a = p.cfg.width_of_height * height_m * depth.min(height_m);
    if a <= 0.0 {
        return f64::INFINITY;
    }
    math::cbrt(mech_power_w(met, mass_kg, 0.22) / (0.5 * 1000.0 * WADE_CD * a))
}

/// Walking speed of an age.
pub fn walk_base(age: f64) -> f64 {
    interp(&WALK_MS, age)
}

/// \[NEW\] \[unverified\] Age from which somebody stands and walks by himself, human years.
pub const STAND_AGE_Y: f64 = 1.0;

/// \[NEW\] Is he of an age to stand on his feet: a younger one lies or is carried.
pub fn stands_at(human_age_y: f64) -> bool {
    human_age_y >= STAND_AGE_Y
}

/// Sprint speed of a mover (lying: crawl), without the effort: `speed_ms` applies `effort_speed`.
pub fn sprint_ms(v: &MoverView) -> f64 {
    let s = v.speed_cap * we_checks::body_ref::REF_SPRINT_M_S * v.pace;
    if v.lying {
        s * CRAWL_SHARE
    } else {
        s
    }
}

/// Swim speed of a mover: still_speed(skill, 1) * min(1, speed/healthy speed) * effort * pace.
pub fn swim_speed(v: &MoverView, p: &BodyParams) -> f64 {
    let lame = if v.healthy_speed_cap > 0.0 {
        (v.speed_cap / v.healthy_speed_cap).min(1.0)
    } else {
        0.0
    };
    crate::swim::still_speed(v.swim_skill, 1.0, p) * lame * v.effort_speed * v.pace
}

/// speed_ms(view, mode, env) of s06 3.6.
pub fn speed_ms(v: &MoverView, mode: Gait, env: &MoveEnv, p: &BodyParams) -> f64 {
    let sprint = sprint_ms(v);
    if v.lying {
        return sprint * v.effort_speed;
    }
    if env.depth_m >= p.cfg.swim_depth_frac * v.height_m {
        return swim_speed(v, p);
    }
    let healthy = v.healthy_speed_cap * we_checks::body_ref::REF_SPRINT_M_S * v.pace;
    let lame = if healthy > 0.0 {
        (sprint / healthy).min(1.0)
    } else {
        0.0
    };
    let mut s = match mode {
        Gait::Walk => (walk_base(v.age) * v.pace * lame).min(sprint),
        Gait::Run => p.cfg.run_of_sprint * sprint,
        Gait::Sprint => sprint,
    };
    let load = env.load_kg + v.load_frac * v.mass_kg;
    s *= tobler_factor(env.slope) * load_speed_factor(v.mass_kg, load, env.ground.eta(), p);
    if env.ground.is_ice() {
        let ice = &p.cfg.ice_speed;
        s *= match mode {
            Gait::Walk => ice.walk,
            Gait::Run => ice.run,
            Gait::Sprint => ice.sprint,
        };
    }
    if env.depth_m > 0.0 {
        // the effort is that of a human gait of the same kind, not that of a human at this speed
        let met = if mode == Gait::Walk {
            met_of_speed(walk_base(v.age))
        } else {
            met_of_speed(if v.pace > 0.0 { s / v.pace } else { 0.0 })
        };
        s = s.min(wade_speed(v.height_m, v.mass_kg, env.depth_m, met, p));
    }
    s * dark_factor(env.lux) * v.effort_speed
}

/// Step length = 0.415 height.
pub fn step_length(height_m: f64) -> f64 {
    STEP_SHARE * height_m
}

/// Seconds to rise from lying: ROUND_S/2 (1 + rise_load load_frac); inf if no speed.
pub fn rise_seconds(speed_cap: f64, load_frac: f64, p: &BodyParams) -> f64 {
    if speed_cap <= 0.0 {
        return f64::INFINITY;
    }
    ROUND_S / 2.0 * (1.0 + p.cfg.rise_load * load_frac)
}

/// Required friction on an incline: (mu + t)/(1 - mu t), t = |slope|; inf if 1 - mu t <= 0.
pub fn required_friction(slope: f64, mode: Gait, p: &BodyParams) -> f64 {
    let mu = match mode {
        Gait::Walk => p.cfg.required_cof.walk,
        Gait::Run => p.cfg.required_cof.run,
        Gait::Sprint => p.cfg.required_cof.sprint,
    };
    let t = slope.abs();
    let d = 1.0 - mu * t;
    if d <= 0.0 {
        f64::INFINITY
    } else {
        (mu + t) / d
    }
}

/// Fall chance per step: 0 if have >= need, else min(1, k (1 - have/need)^2 max(1, 2 - agility)).
pub fn fall_chance(env: &MoveEnv, mode: Gait, agility: f64, p: &BodyParams) -> f64 {
    let have = env.ground.cof();
    let need = required_friction(env.slope, mode, p);
    if have >= need {
        return 0.0;
    }
    let deficit = if need.is_infinite() {
        1.0
    } else {
        1.0 - have / need
    };
    (p.cfg.slip_k * deficit * deficit * (2.0 - agility).max(1.0)).min(1.0)
}

/// roll_fall(steps): total = 1 - (1-p)^steps; falls when roll(1..=10000) <= round(total 10000).
pub fn roll_fall(
    p_step: f64,
    steps: u32,
    dice: &we_checks::DiceSource,
    key: &we_checks::RollKey,
) -> bool {
    let total = 1.0 - math::powi(1.0 - p_step.clamp(0.0, 1.0), steps as i32);
    f64::from(dice.roll(key, 10_000)) <= (total * 10_000.0).round()
}

// ------------------------------------------------------------------------- carry and drag

/// Body density for drag, kg/m3 (owner body.density).
pub const BODY_DENSITY: f64 = 1000.0;

/// Where the drag happens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum DragMedium {
    Land,
    Wade { depth_m: f64 },
    Water,
}

/// A drag environment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DragEnv {
    pub medium: DragMedium,
    pub ground: Ground,
    pub slope: f64,
    /// Surface gravity of the planet, m/s2.
    pub g_m_s2: f64,
}

impl DragEnv {
    /// Land, given ground, slope and gravity (m/s2).
    pub fn land(ground: Ground, slope: f64, g: f64) -> DragEnv {
        DragEnv {
            medium: DragMedium::Land,
            ground,
            slope,
            g_m_s2: g,
        }
    }
    /// The same environment on a planet of surface gravity `g` (m/s2).
    pub fn with_g(mut self, g: f64) -> DragEnv {
        self.g_m_s2 = g;
        self
    }
    /// The gravity the drag uses.
    pub fn g(&self) -> f64 {
        self.g_m_s2
    }
}

/// A carrier of a drag plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Carrier {
    pub view: MoverView,
    /// Maximum force, N (exertion::max_force_n).
    pub max_force_n: f64,
}

/// Submerged apparent mass of body and gear.
pub fn apparent_kg(body: f64, gear: f64, p: &BodyParams) -> f64 {
    body * (1.0 - 1000.0 / p.cfg.density) + gear * (1.0 - 1000.0 / p.cfg.gear_density)
}

/// need_force(body, gear, env, v), N.
pub fn need_force(body: f64, gear: f64, env: &DragEnv, v: f64, p: &BodyParams) -> f64 {
    let g = env.g();
    let m = body + gear;
    let a = math::atan(env.slope);
    let mu = env.ground.drag_mu();
    let drag = 0.5 * 1000.0 * p.cfg.cda_tow_m2 * v * v;
    let app = apparent_kg(body, gear, p);
    match env.medium {
        DragMedium::Land => mu * m * g * math::cos(a) + m * g * math::sin(a),
        DragMedium::Wade { depth_m } => {
            let sub = (depth_m / p.cfg.shallow_lying_m).min(1.0);
            let ap = m - sub * (m - app);
            mu * ap.max(0.0) * g + drag * sub + ap * g * math::sin(a)
        }
        DragMedium::Water => (if app > 0.0 { mu * app * g } else { 0.0 }) + drag,
    }
}

/// drag_plan(carriers, body_kg, gear_kg, env, dist) of s06 3.7.
pub fn drag_plan(
    carriers: &[Carrier],
    body_kg: f64,
    gear_kg: f64,
    env: &DragEnv,
    dist_m: f64,
    p: &BodyParams,
) -> DragPlan {
    let mut order: Vec<usize> = (0..carriers.len()).collect();
    order.sort_by(|&a, &b| {
        carriers[b]
            .max_force_n
            .total_cmp(&carriers[a].max_force_n)
            .then(a.cmp(&b))
    });
    let active: Vec<usize> = order.into_iter().take(p.cfg.max_pullers as usize).collect();
    let force: f64 = active.iter().map(|&i| carriers[i].max_force_n).sum();
    let stat = need_force(body_kg, gear_kg, env, 0.0, p);
    let impossible = |need: f64, force: f64, frac: f64| DragPlan {
        possible: false,
        speed_ms: 0.0,
        seconds: None,
        met: 1.0,
        redundant: Vec::new(),
        need_n: need,
        force_n: force,
        frac_of_max: frac,
        reason: None,
    };
    if active.is_empty() || force <= 0.0 || stat / force > 1.0 {
        return impossible(
            stat,
            force,
            if force > 0.0 {
                stat / force
            } else {
                f64::INFINITY
            },
        );
    }
    let in_water = matches!(env.medium, DragMedium::Water);
    let speed_of = |c: &Carrier| -> f64 {
        if in_water {
            swim_speed(&c.view, p)
        } else {
            let mut v = c.view.clone();
            v.load_frac = 0.0;
            p.cfg.backward_of_walk
                * speed_ms(
                    &v,
                    Gait::Walk,
                    &MoveEnv {
                        slope: env.slope,
                        ground: env.ground,
                        ..MoveEnv::default()
                    },
                    p,
                )
        }
    };
    let cap = active
        .iter()
        .map(|&i| speed_of(&carriers[i]))
        .fold(f64::INFINITY, f64::min);
    let (met_full, eff) = if in_water {
        (7.0, SWIM_EFF)
    } else {
        (7.8, 0.22)
    };
    let power: f64 = active
        .iter()
        .map(|&i| {
            mech_power_w(met_full, carriers[i].view.mass_kg, eff) * carriers[i].view.effort_speed
        })
        .sum();
    let need_at = |v: f64| need_force(body_kg, gear_kg, env, v, p);
    let v = if cap <= 0.0 || !cap.is_finite() {
        0.0
    } else if need_at(cap) * cap <= power {
        cap
    } else {
        let (mut lo, mut hi) = (0.0, cap);
        for _ in 0..50 {
            let mid = 0.5 * (lo + hi);
            if need_at(mid) * mid > power {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        0.5 * (lo + hi)
    };
    if v <= 0.0 {
        return impossible(stat, force, stat / force);
    }
    let need = need_at(v);
    let mut seconds = dist_m / v;
    let hold = crate::exertion::hold_time_s(need / force);
    if hold > 0.0 && hold < seconds {
        seconds += (seconds / hold - 1.0) * p.cfg.grip_recover_tau_s;
    }
    let met = 1.0 + (met_full - 1.0) * (need * v / power.max(1e-9)).min(1.0);
    let mut k = active.len();
    for n in 1..=active.len() {
        let f: f64 = active[..n].iter().map(|&i| carriers[i].max_force_n).sum();
        let pw: f64 = active[..n]
            .iter()
            .map(|&i| {
                mech_power_w(met_full, carriers[i].view.mass_kg, eff)
                    * carriers[i].view.effort_speed
            })
            .sum();
        if f >= need && need * v <= pw * 1.001 {
            k = n;
            break;
        }
    }
    let mut redundant: Vec<u32> = active[k..].iter().map(|&i| i as u32).collect();
    redundant.extend(
        carriers
            .iter()
            .enumerate()
            .filter(|(i, _)| !active.contains(i))
            .map(|(i, _)| i as u32),
    );
    redundant.sort_unstable();
    DragPlan {
        possible: true,
        speed_ms: v,
        seconds: Some(seconds),
        met,
        redundant,
        need_n: need,
        force_n: force,
        frac_of_max: need / force,
        reason: None,
    }
}

/// A carry plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CarryPlan {
    pub possible: bool,
    pub limit_kg: f64,
    pub speed_ms: f64,
    pub seconds: Option<f64>,
    pub met: f64,
}

/// Heaviest load a body carries, kg: carry_max_of_force x max_force / g (s06 3.7).
pub fn carry_limit_kg(max_force_n: f64, g: f64, p: &BodyParams) -> f64 {
    p.cfg.carry_max_of_force * max_force_n / g
}

/// Hands of a human body.
pub const HANDS: u8 = 2;

/// \[NEW\] What a body can take into its hands and carry now (s09 3.18 hold check, s13 `body.can_hold`):
/// plain data, so an item registry can ask without knowing the body. Made by `Body::hold_limits`.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HoldLimits {
    /// Heaviest load carried in all, kg: the limit of `carry_plan`.
    pub carry_kg: f64,
    /// Heaviest thing one hand holds, kg.
    pub one_hand_kg: f64,
    /// Hands that can grasp, free or not.
    pub hands: u8,
}

impl HoldLimits {
    /// Limits of a body with this maximal force and this many usable hands under gravity 'g', m/s2.
    ///
    /// `max_force_n` is the force of one hand as the mean over both arms (the arm wounds enter the
    /// strength as (left + right)/2, s06), so an arm that bears nothing halves it. `hand_force_n` is the force of a
    /// hand that is left: a wound on the other arm takes nothing from it. \[NEW\] \[unverified\]
    pub fn of(
        max_force_n: f64,
        hand_force_n: f64,
        hands: u8,
        g: f64,
        p: &BodyParams,
    ) -> HoldLimits {
        let one_hand_kg = if hands == 0 { 0.0 } else { hand_force_n / g };
        HoldLimits {
            carry_kg: carry_limit_kg(max_force_n, g, p),
            one_hand_kg,
            hands,
        }
    }

    /// Can the body take a thing of `kg` into its hands, with `held_kg` in them already and `hands_used`
    /// of them taken? False, in the order of s03 3.34: a mass that is not finite or not above 0; no usable
    /// hand; no free hand; too heavy, for the free hands \[NEW\] \[unverified\] or, together with what is
    /// held, for the body. Only the order is that of s03 3.34: the mass limit is the carry limit of s06 3.5 and
    /// 3.7 at the gravity the limits were made for. Sleep is not checked here: the caller refuses who is
    /// asleep (s13 6.3.1).
    pub fn can_hold(&self, kg: f64, held_kg: f64, hands_used: u8) -> bool {
        if !kg.is_finite() || kg <= 0.0 {
            return false;
        }
        let free = self.hands.saturating_sub(hands_used);
        free > 0
            && kg <= self.one_hand_kg * f64::from(free)
            && held_kg >= 0.0
            && held_kg + kg <= self.carry_kg
    }

    /// Can the body carry `total_kg` in all (hands, bag, clothes)?
    pub fn load_ok(&self, total_kg: f64) -> bool {
        (0.0..=self.carry_kg).contains(&total_kg)
    }
}

/// carry_plan(view, load): limit = 2 max_force/g; speed with the load; MET from Pandolf.
pub fn carry_plan(
    v: &MoverView,
    max_force_n: f64,
    load_kg: f64,
    env: &MoveEnv,
    dist_m: f64,
    g: f64,
    p: &BodyParams,
) -> CarryPlan {
    let limit = carry_limit_kg(max_force_n, g, p);
    if load_kg > limit {
        return CarryPlan {
            possible: false,
            limit_kg: limit,
            speed_ms: 0.0,
            seconds: None,
            met: 1.0,
        };
    }
    let mut e = env.clone();
    e.load_kg += load_kg;
    let s = speed_ms(v, Gait::Walk, &e, p);
    let total_load = load_kg + v.load_frac * v.mass_kg;
    let met = pandolf_w(
        v.mass_kg,
        total_load,
        s,
        100.0 * env.slope,
        env.ground.eta(),
    ) / (v.mass_kg * 3.5 / 1000.0 * 20.9 * 1000.0 / 60.0);
    CarryPlan {
        possible: s > 0.0,
        limit_kg: limit,
        speed_ms: s,
        seconds: (s > 0.0).then(|| dist_m / s),
        met,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_checks::body_ref::G;
    fn adult() -> MoverView {
        MoverView {
            age: 30.0,
            height_m: 1.75,
            mass_kg: 70.0,
            speed_cap: 0.97,
            healthy_speed_cap: 0.97,
            effort_speed: 1.0,
            lying: false,
            agility: 1.0,
            strength: 1.0,
            swim_skill: 45.0,
            load_frac: 0.0,
            pace: 1.0,
        }
    }

    #[test]
    fn the_pace_of_the_species_scales_every_gait() {
        let p = BodyParams::default();
        // a floor: bare earth already slows a walk
        let flat = MoveEnv {
            ground: Ground::Floor,
            ..MoveEnv::default()
        };
        let of = |pace: f64, speed_cap: f64| MoverView {
            speed_cap,
            healthy_speed_cap: 1.0,
            pace,
            ..adult()
        };
        let slug = of(0.015, 1.0);
        assert!((speed_ms(&slug, Gait::Walk, &flat, &p) - 0.02145).abs() < 1e-9);
        assert!((speed_ms(&slug, Gait::Sprint, &flat, &p) - 0.1125).abs() < 1e-9);
        assert!((swim_speed(&slug, &p) - 0.015 * swim_speed(&of(1.0, 1.0), &p)).abs() < 1e-12);
        // the lameness counts once
        assert!((speed_ms(&of(0.015, 0.5), Gait::Walk, &flat, &p) - 0.010725).abs() < 1e-9);
        assert!((speed_ms(&of(2.5, 1.0), Gait::Walk, &flat, &p) - 3.575).abs() < 1e-9);
        // who does not move at all wades nowhere, without a NaN
        let wade = MoveEnv {
            depth_m: 0.5,
            ..flat
        };
        for mode in [Gait::Walk, Gait::Run, Gait::Sprint] {
            assert_eq!(speed_ms(&of(0.0, 1.0), mode, &wade, &p), 0.0, "{mode:?}");
        }
    }

    #[test]
    fn speeds() {
        let p = BodyParams::default();
        let v = adult();
        let w = speed_ms(&v, Gait::Walk, &MoveEnv::default(), &p);
        assert!((1.0..1.6).contains(&w), "{w}");
        assert!(
            speed_ms(&v, Gait::Sprint, &MoveEnv::default(), &p)
                > speed_ms(&v, Gait::Run, &MoveEnv::default(), &p)
        );
        let ice = MoveEnv {
            ground: Ground::Ice,
            ..MoveEnv::default()
        };
        assert!(speed_ms(&v, Gait::Walk, &ice, &p) < w);
        let dark = MoveEnv {
            lux: Some(0.1),
            ..MoveEnv::default()
        };
        assert!((speed_ms(&v, Gait::Walk, &dark, &p) - 0.45 * w).abs() < 1e-12);
        let up = MoveEnv {
            slope: 0.2,
            ..MoveEnv::default()
        };
        assert!(speed_ms(&v, Gait::Walk, &up, &p) < w);
        let deep = MoveEnv {
            depth_m: 1.5,
            ..MoveEnv::default()
        };
        assert!((speed_ms(&v, Gait::Walk, &deep, &p) - swim_speed(&v, &p)).abs() < 1e-12);
        let wade = MoveEnv {
            depth_m: 0.8,
            ..MoveEnv::default()
        };
        assert!(
            speed_ms(&v, Gait::Run, &wade, &p) < speed_ms(&v, Gait::Run, &MoveEnv::default(), &p)
        );
        let mut lying = v.clone();
        lying.lying = true;
        assert!(
            (speed_ms(&lying, Gait::Walk, &MoveEnv::default(), &p) - 0.97 * 7.5 * 0.15).abs()
                < 1e-12
        );
        lying.effort_speed = 0.6;
        assert!(
            (speed_ms(&lying, Gait::Walk, &MoveEnv::default(), &p) - 0.6 * 0.97 * 7.5 * 0.15).abs()
                < 1e-12,
            "a spent body crawls slower"
        );
        assert!((tobler_factor(-0.05) - math::exp(0.175)).abs() < 1e-12);
        assert!((tobler_factor(0.0) - 1.0).abs() < 1e-12);
    }

    /// A dry, level, waterless point.
    fn dry_level() -> BodyEnv {
        BodyEnv {
            slope_deg: Some(0.0),
            surface: Some(Surface::Dry),
            depth_m: Some(0.0),
            ..BodyEnv::default()
        }
    }

    #[test]
    fn body_env_sets_the_move_cost() {
        let p = BodyParams::default();
        let v = adult();
        let walk = |env: &BodyEnv, load_kg: f64| {
            speed_ms(
                &v,
                Gait::Walk,
                &MoveEnv {
                    load_kg,
                    ..MoveEnv::from_body_env(env)
                },
                &p,
            )
        };
        let base = walk(&dry_level(), 0.0);
        assert_eq!(base, speed_ms(&v, Gait::Walk, &MoveEnv::default(), &p));

        let hill = walk(
            &BodyEnv {
                slope_deg: Some(15.0),
                ..dry_level()
            },
            0.0,
        );
        assert!(
            (hill - base * tobler_factor(math::tan(15f64.to_radians()))).abs() < 1e-12
                && hill < base,
            "{hill} {base}"
        );
        let loaded = walk(&dry_level(), 30.0);
        assert!(loaded < base, "{loaded} {base}");
        for s in [Surface::Mud, Surface::Snow] {
            let w = walk(
                &BodyEnv {
                    surface: Some(s),
                    ..dry_level()
                },
                30.0,
            );
            assert!(w < loaded, "{s}: {w} {loaded}");
        }
        let ice = walk(
            &BodyEnv {
                surface: Some(Surface::Ice),
                ..dry_level()
            },
            0.0,
        );
        assert!(ice < base, "{ice} {base}");
        let dark = walk(
            &BodyEnv {
                lux: Some(0.1),
                ..dry_level()
            },
            0.0,
        );
        assert!((dark - 0.45 * base).abs() < 1e-12, "{dark} {base}");
        let wade = walk(
            &BodyEnv {
                depth_m: Some(0.8),
                ..dry_level()
            },
            0.0,
        );
        assert!(wade > 0.0 && wade < base, "{wade} {base}");
    }

    #[test]
    fn body_env_cliff_has_no_speed_and_no_nan() {
        let p = BodyParams::default();
        for depth_m in [0.0, 0.5] {
            let env = MoveEnv {
                load_kg: 10.0,
                ..MoveEnv::from_body_env(&BodyEnv {
                    slope_deg: Some(90.0),
                    depth_m: Some(depth_m),
                    ..dry_level()
                })
            };
            assert!(env.slope.is_finite() && env.slope > 1e6, "{}", env.slope);
            for mode in [Gait::Walk, Gait::Run, Gait::Sprint] {
                let s = speed_ms(&adult(), mode, &env, &p);
                assert!((0.0..1e-9).contains(&s), "{mode:?} at {depth_m} m: {s}");
            }
        }
    }

    #[test]
    fn body_env_unknowns_and_every_surface() {
        // nothing known: the default environment, and the darkness stays unknown
        assert_eq!(
            MoveEnv::from_body_env(&BodyEnv::default()),
            MoveEnv::default()
        );
        let full = BodyEnv {
            slope_deg: Some(45.0),
            surface: Some(Surface::Mud),
            depth_m: Some(0.3),
            lux: Some(5.0),
            ..BodyEnv::default()
        };
        let m = MoveEnv::from_body_env(&full);
        assert!((m.slope - 1.0).abs() < 1e-12, "{}", m.slope);
        assert_eq!(
            (m.ground, m.depth_m, m.lux, m.load_kg),
            (Ground::Mud, 0.3, Some(5.0), 0.0)
        );

        let want = [
            Ground::Dirt,
            Ground::Mud,
            Ground::Snow,
            Ground::Ice,
            Ground::Riverbed,
        ];
        let got: Vec<Ground> = Surface::ALL
            .iter()
            .map(|&s| {
                MoveEnv::from_body_env(&BodyEnv {
                    surface: Some(s),
                    ..dry_level()
                })
                .ground
            })
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn dry_ground_indoors_is_a_floor_and_nothing_else_changes() {
        for &s in Surface::ALL.iter() {
            let env = BodyEnv {
                surface: Some(s),
                slope_deg: Some(5.0),
                depth_m: Some(0.1),
                lux: Some(3.0),
                ..BodyEnv::default()
            };
            let open = MoveEnv {
                load_kg: 7.0,
                ..MoveEnv::from_body_env(&env)
            };
            let want = MoveEnv {
                ground: if s == Surface::Dry {
                    Ground::Floor
                } else {
                    open.ground
                },
                ..open.clone()
            };
            assert_eq!(open.on_floor(), want, "{s}");
        }
        let p = BodyParams::default();
        let earth = MoveEnv::from_body_env(&dry_level());
        let walk = |env: &MoveEnv| speed_ms(&adult(), Gait::Walk, env, &p);
        assert!(walk(&earth.clone().on_floor()) > walk(&earth));
    }

    #[test]
    fn load_and_slip() {
        let p = BodyParams::default();
        assert_eq!(load_speed_factor(70.0, 0.0, 1.0, &p), 1.0);
        let heavy = load_speed_factor(70.0, 60.0, 2.1, &p);
        assert!(heavy < 0.8);
        assert_eq!(fall_chance(&MoveEnv::default(), Gait::Walk, 1.0, &p), 0.0);
        let ice = MoveEnv {
            ground: Ground::WetIce,
            ..MoveEnv::default()
        };
        let c = fall_chance(&ice, Gait::Sprint, 0.5, &p);
        assert!(c > 0.0 && c <= 1.0);
        assert!(required_friction(10.0, Gait::Sprint, &p).is_infinite());
    }

    #[test]
    fn drag_and_carry() {
        let p = BodyParams::default();
        let c = Carrier {
            view: adult(),
            max_force_n: crate::exertion::max_force_n(1.0, 70.0, 1.0, None),
        };
        let env = DragEnv::land(Ground::Grass, 0.0, G);
        let one = drag_plan(std::slice::from_ref(&c), 70.0, 0.0, &env, 10.0, &p);
        assert!(one.possible, "{one:?}");
        let two = drag_plan(&[c.clone(), c.clone()], 70.0, 0.0, &env, 10.0, &p);
        assert!(two.possible && two.speed_ms >= one.speed_ms - 1e-9);
        let none = drag_plan(std::slice::from_ref(&c), 700.0, 0.0, &env, 10.0, &p);
        assert!(!none.possible);
        // the planet's own g: friction and slope force scale with it
        let moon = env.clone().with_g(1.62);
        let ratio = need_force(70.0, 0.0, &moon, 0.0, &p) / need_force(70.0, 0.0, &env, 0.0, &p);
        assert!((ratio - 1.62 / G).abs() < 1e-12, "{ratio}");
        let heavy = 150.0 * c.max_force_n / need_force(100.0, 0.0, &env, 0.0, &p);
        assert!(
            !drag_plan(std::slice::from_ref(&c), heavy, 0.0, &env, 10.0, &p).possible,
            "too heavy at 1 g"
        );
        assert!(
            drag_plan(std::slice::from_ref(&c), heavy, 0.0, &moon, 10.0, &p).possible,
            "the same load slides on the moon"
        );
        assert_eq!(env.g(), G);
        let light = MoverView::light(30.0, 1.75, 70.0);
        assert!(speed_ms(&light, Gait::Walk, &MoveEnv::default(), &p) > 0.5);
        let water = DragEnv {
            medium: DragMedium::Water,
            ground: Ground::Riverbed,
            slope: 0.0,
            g_m_s2: G,
        };
        assert!(drag_plan(std::slice::from_ref(&c), 70.0, 0.0, &water, 10.0, &p).possible);
        let cp = carry_plan(
            &adult(),
            c.max_force_n,
            20.0,
            &MoveEnv::default(),
            100.0,
            G,
            &p,
        );
        assert!(cp.possible && cp.met > 1.0);
        assert!(
            !carry_plan(
                &adult(),
                c.max_force_n,
                200.0,
                &MoveEnv::default(),
                100.0,
                G,
                &p
            )
            .possible
        );
    }

    #[test]
    fn hold_limits_follow_the_carry_limit_and_the_free_hands() {
        let p = BodyParams::default();
        // the reference adult: 41 kgf in each hand, twice that carried
        let force = crate::exertion::max_force_n(1.0, 70.0, 1.0, None);
        let two = HoldLimits::of(force, force, HANDS, G, &p);
        assert_eq!(
            two.carry_kg,
            carry_plan(&adult(), force, 1.0, &MoveEnv::default(), 1.0, G, &p).limit_kg
        );
        assert!(
            (two.one_hand_kg - 41.0).abs() < 1e-9 && (two.carry_kg - 82.0).abs() < 1e-9,
            "{two:?}"
        );

        assert!(two.can_hold(50.0, 0.0, 0), "with both hands");
        assert!(
            !two.can_hold(50.0, 0.0, 1),
            "too heavy for the hand that is left"
        );
        assert!(two.can_hold(30.0, 40.0, 1));
        assert!(
            !two.can_hold(30.0, 60.0, 1),
            "too heavy together with what is held"
        );
        for used in [2, 3, u8::MAX] {
            assert!(!two.can_hold(0.1, 0.0, used), "no free hand: {used}");
        }
        for kg in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(!two.can_hold(kg, 0.0, 0), "{kg} kg");
        }
        assert!(!two.can_hold(1.0, f64::NAN, 0) && !two.can_hold(1.0, -5.0, 0));

        assert!(two.load_ok(0.0) && two.load_ok(two.carry_kg));
        assert!(!two.load_ok(two.carry_kg + 0.01) && !two.load_ok(f64::NAN) && !two.load_ok(-1.0));

        // one arm out: half the mean force, the other hand as strong as before
        let one = HoldLimits::of(force / 2.0, force, 1, G, &p);
        assert!(
            (one.one_hand_kg - two.one_hand_kg).abs() < 1e-9
                && (one.carry_kg - two.carry_kg / 2.0).abs() < 1e-9,
            "{one:?}"
        );
        // half the gravity: the same force lifts twice the mass
        let light = HoldLimits::of(force, force, HANDS, G / 2.0, &p);
        assert!(
            (light.carry_kg - 2.0 * two.carry_kg).abs() < 1e-9
                && (light.one_hand_kg - 2.0 * two.one_hand_kg).abs() < 1e-9,
            "{light:?}"
        );
        assert!(
            carry_plan(
                &adult(),
                force,
                120.0,
                &MoveEnv::default(),
                1.0,
                G / 2.0,
                &p
            )
            .limit_kg
                > 120.0
        );
        let none = HoldLimits::of(force, force, 0, G, &p);
        assert!(
            none.one_hand_kg == 0.0 && !none.can_hold(0.1, 0.0, 0),
            "no usable hand"
        );
    }
}
