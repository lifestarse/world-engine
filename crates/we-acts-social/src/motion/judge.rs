use super::*;

// ---------------------------------------------------------------------------------------------
// Delegation and plan (s13 4.3.1)
// ---------------------------------------------------------------------------------------------

/// The delegate of a frame, if any.
pub fn delegate_of(f: &MFrame, x: &MFacts) -> Option<Delegate> {
    let c = class(f.cls);
    if c.delegate.is_empty() {
        return None;
    }
    let find = |k: DelKey| c.delegate.iter().find(|(d, _, _)| *d == k).copied();
    let mk = |(_, to, verb): (DelKey, Subsystem, &str), target: Option<Ent>| {
        let tk = match target.as_ref().and_then(|t| x.ents.get(t)).map(|e| e.kind) {
            Some(EntKind::Person) | Some(EntKind::Beast) => TargetKind::Person,
            Some(EntKind::Thing) => TargetKind::Item,
            Some(_) => TargetKind::Place,
            None => TargetKind::None,
        };
        let mut d = Delegate::new(to, verb, target, tk);
        if let Some(m) = f.manner {
            d = d.arg("manner", m.key());
        }
        d
    };
    let target = f.destination.clone().or_else(|| f.patient.clone());
    if let Some(d) = find(DelKey::Any) {
        return Some(mk(d, target));
    }
    let dest_kind = x.get(&f.destination).map(|e| e.kind);
    if dest_kind == Some(EntKind::Place) {
        if x.in_scene {
            if let Some(d) = find(DelKey::Place) {
                return Some(mk(d, f.destination.clone()));
            }
        }
        if let Some(d) = find(DelKey::WorldPlace) {
            return Some(mk(d, f.destination.clone()));
        }
    }
    if let Some(d) = find(DelKey::Person) {
        if x.get(&f.patient).is_some_and(|p| p.kind == EntKind::Person) {
            return Some(mk(d, f.patient.clone()));
        }
    }
    if let Some(d) = find(DelKey::PickUp) {
        if x.get(&f.patient).is_some_and(|p| {
            p.kind == EntKind::Thing && p.mass_kg.is_some_and(|m| m <= x.actor.one_hand_kg)
        }) {
            return Some(mk(d, f.patient.clone()));
        }
    }
    let away = f.manner == Some(MManner::Away) || (f.source.is_some() && f.destination.is_none());
    if away {
        if let Some(d) = find(DelKey::Away) {
            return Some(mk(d, f.source.clone()));
        }
    }
    if f.destination.is_some() {
        if let Some(d) = find(DelKey::Toward) {
            return Some(mk(d, f.destination.clone()));
        }
    }
    if c.pace == PaceKind::Delegate || f.cls == MCls::Walk {
        if let Some(d) = find(DelKey::Toward)
            .or_else(|| find(DelKey::WorldPlace))
            .or_else(|| find(DelKey::Place))
        {
            return Some(mk(d, target));
        }
    }
    None
}

pub fn decompose(f: &MFrame, x: &MFacts) -> MPlan {
    match delegate_of(f, x) {
        Some(d) => MPlan::Delegate(d),
        None => MPlan::Plan(class(f.cls).prims.iter().map(|p| (*p, f.manner)).collect()),
    }
}

impl ReasonKey for MReason {
    fn key(&self) -> &'static str {
        MReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use MReason as R;
        match self {
            R::Unconscious | R::Asleep => RefuseReason::BodyDown,
            R::SpeciesCannot => RefuseReason::SpeciesCannot,
            R::NoLegs | R::Lying | R::AlreadyRiding | R::NotRiding | R::NotHigh => {
                RefuseReason::BodyPosture
            }
            R::NoHands | R::HandsBusy => RefuseReason::BodyNoHands,
            R::NotVisible => RefuseReason::ThingNotSeen,
            R::Unclear | R::SelfTarget => RefuseReason::Unclear,
            R::Nothing | R::NoTarget | R::NoBeast | R::NoBoat | R::NoCart | R::NoTeam => {
                RefuseReason::ThingNone
            }
            R::WontRoll | R::NothingToGrip | R::NoSail | R::BeastTooSmall => {
                RefuseReason::ThingUnfit
            }
            R::Nowhere | R::NotThere | R::CantReach => RefuseReason::ThingNoReach,
            R::BoatOnLand
            | R::WrongMediumWater
            | R::WrongMediumLand
            | R::NoFord
            | R::TooDeep
            | R::NoWind => RefuseReason::PlaceMedium,
            R::CantMove | R::CantLift => RefuseReason::BodyWeak,
        }
    }
}

pub(in super::super) fn rf(r: MReason, attempt: bool) -> Result<(), Refusal<MReason>> {
    Err(Refusal::new(r, attempt))
}

/// Allowed entity kinds of a role in a class.
pub(in super::super) fn allowed(cls: MCls, role: Role) -> &'static [EntKind] {
    use EntKind as E;
    match (cls, role) {
        (MCls::Mount | MCls::Ride, Role::Instrument) => &[E::Beast],
        (MCls::Drive | MCls::Row | MCls::Sail, Role::Instrument) => &[E::Thing],
        (MCls::Lead | MCls::Follow, Role::Patient) => &[E::Person, E::Beast],
        (MCls::Drag | MCls::Push, Role::Patient) => &[E::Person, E::Beast, E::Thing],
        (MCls::Roll | MCls::Lift | MCls::Load | MCls::Unload, Role::Patient) => &[E::Thing],
        (MCls::Load, Role::Destination) => &[E::Thing, E::Beast],
        (MCls::Unload, Role::Source) => &[E::Thing, E::Beast],
        (MCls::Climb | MCls::Jump, Role::Destination) => &[E::Thing, E::Zone, E::Exit, E::Place],
        _ => &[E::Person, E::Beast, E::Thing, E::Zone, E::Exit, E::Place],
    }
}

pub(in super::super) fn vehicle_of<'a>(f: &MFrame, x: &'a MFacts, tag: &str) -> Option<&'a PEnt> {
    x.get(&f.instrument)
        .filter(|e| e.tags.contains(tag))
        .or_else(|| x.get(&x.actor.aboard).filter(|e| e.tags.contains(tag)))
}

pub(in super::super) fn ford_zone<'a>(f: &MFrame, x: &'a MFacts) -> Option<&'a PEnt> {
    [&f.place, &f.destination]
        .into_iter()
        .filter_map(|r| x.get(r))
        .find(|e| e.kind == EntKind::Zone && e.depth_m.is_some_and(|d| d > 0.0))
}

/// Judge a frame: Ok or a refusal with its attempt flag. Society never refuses (see society_flags).
pub fn judge(f: &MFrame, x: &MFacts) -> Result<(), Refusal<MReason>> {
    let c = class(f.cls);
    let a = &x.actor;
    if !a.alive || !a.conscious {
        return rf(MReason::Unconscious, false);
    }
    if c.awake && a.asleep {
        return rf(MReason::Asleep, false);
    }
    if let Some(ab) = c.ability {
        if !a.abilities.contains(&ab) {
            return rf(MReason::SpeciesCannot, false);
        }
    }
    if c.legs && !a.legs && a.riding.is_none() {
        return rf(MReason::NoLegs, true);
    }
    if c.limbs_any && !a.legs && a.hand_fn <= 0.0 {
        return rf(MReason::NoLegs, true);
    }
    if c.hands > 0 {
        if a.hand_fn <= 0.0 {
            return rf(MReason::NoHands, true);
        }
        if a.hands_max < c.hands {
            return rf(MReason::SpeciesCannot, false);
        }
        if a.hands < c.hands {
            return rf(MReason::HandsBusy, true);
        }
    }
    if c.not_lying && matches!(a.posture, Posture::LieDown | Posture::LieUp) {
        return rf(MReason::Lying, false);
    }
    if c.mount && a.riding.is_some() {
        return rf(MReason::AlreadyRiding, false);
    }
    if c.riding && a.riding.is_none() {
        return rf(MReason::NotRiding, false);
    }
    if c.elevated && a.elevated_m <= 0.0 {
        return rf(MReason::NotHigh, false);
    }
    // Roles: perceived and of an allowed kind.
    for (role, r) in [
        (Role::Patient, &f.patient),
        (Role::Instrument, &f.instrument),
        (Role::Source, &f.source),
        (Role::Destination, &f.destination),
        (Role::Place, &f.place),
    ] {
        if let Some(e) = r {
            match x.ents.get(e) {
                Some(p) if p.seen => {
                    if !allowed(f.cls, role).contains(&p.kind) {
                        return Err(Refusal::new(MReason::Unclear, false).on(role));
                    }
                }
                _ => return Err(Refusal::new(MReason::NotVisible, false).on(role)),
            }
        }
    }
    let patient = x.get(&f.patient);
    if c.patient && patient.is_none() {
        let r = if matches!(
            f.cls,
            MCls::Drag | MCls::Roll | MCls::Push | MCls::Lift | MCls::Load | MCls::Unload
        ) {
            MReason::Nothing
        } else {
            MReason::NoTarget
        };
        return rf(r, false);
    }
    if f.patient == Some(Ent::Actor(a.id)) {
        return rf(MReason::SelfTarget, false);
    }
    if !c.patient_tags_any.is_empty() && patient.is_some_and(|p| !p.has_any(c.patient_tags_any)) {
        return rf(MReason::WontRoll, true);
    }
    if !c.target_tags_any.is_empty() {
        let t = x.get(&f.destination).or(patient);
        if t.is_none_or(|t| !t.has_any(c.target_tags_any)) {
            return rf(MReason::NothingToGrip, t.is_some());
        }
    }
    if !c.dest_tags_any.is_empty() {
        match x.get(&f.destination) {
            None => return rf(MReason::Nowhere, false),
            Some(d) if !d.has_any(c.dest_tags_any) && d.kind != EntKind::Beast => {
                return rf(MReason::Nowhere, true)
            }
            _ => {}
        }
    }
    if c.patient_in_source && patient.is_some_and(|p| p.holder != f.source || f.source.is_none()) {
        return rf(MReason::NotThere, true);
    }
    if c.reach_patient && patient.is_some_and(|p| p.dist_m.unwrap_or(0.0) > LEAD_REACH_M) {
        return rf(MReason::CantReach, true);
    }
    if c.mount {
        let Some(b) = x.get(&f.instrument).filter(|b| b.kind == EntKind::Beast) else {
            return rf(MReason::NoBeast, false);
        };
        if b.dist_m.unwrap_or(0.0) > LEAD_REACH_M {
            return rf(MReason::CantReach, true);
        }
        let bm = b.mass_kg.unwrap_or(0.0);
        if bm <= 0.0 || a.mass_kg + a.load_kg > RIDER_FRAC_MAX * bm {
            return rf(MReason::BeastTooSmall, true);
        }
    }
    if let Some(tag) = c.vehicle {
        let Some(v) = vehicle_of(f, x, tag) else {
            return rf(
                if tag == "boat" {
                    MReason::NoBoat
                } else {
                    MReason::NoCart
                },
                false,
            );
        };
        if c.draft && v.draft.is_none() {
            return rf(MReason::NoTeam, true);
        }
        if c.boat_in_water && !v.in_water {
            return rf(MReason::BoatOnLand, true);
        }
        if !c.boat_tags_any.is_empty() && !v.has_any(c.boat_tags_any) {
            return rf(MReason::NoSail, false);
        }
    }
    let here_land = !a.in_water && x.place.land;
    if let Some(need_land) = c.land {
        let exempt = (f.cls == MCls::Ford && !here_land) || a.riding.is_some();
        if need_land != here_land && !exempt {
            return rf(
                if need_land {
                    MReason::WrongMediumWater
                } else {
                    MReason::WrongMediumLand
                },
                false,
            );
        }
    }
    if c.water_path {
        let Some(z) = ford_zone(f, x) else {
            return rf(MReason::NoFord, false);
        };
        if z.depth_m.unwrap_or(0.0) >= a.wade_max_m {
            return rf(MReason::TooDeep, true);
        }
    }
    if c.wind && x.place.wind_ms < WIND_MIN_MS {
        return rf(MReason::NoWind, true);
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Check spec (s13 4.3.3)
// ---------------------------------------------------------------------------------------------

/// The ford flow index h·v scaled by mass (mass 0 -> infinity).
pub fn ford_hv(depth: f64, flow: f64, mass: f64) -> f64 {
    if mass <= 0.0 {
        return f64::INFINITY;
    }
    depth * flow * (FORD_REF_MASS_KG / mass)
}

/// Check spec of a frame (only classes with a skill).
pub fn check_spec(f: &MFrame, x: &MFacts, jump: Option<&JumpCalc>) -> Option<CheckSpec> {
    let c = class(f.cls);
    let skill = c.skill?;
    let target = x.get(&f.destination).or_else(|| x.get(&f.patient));
    let mut d = c.difficulty.unwrap_or(Difficulty::Average);
    if let Some(by) = c.diff_by {
        d = match by {
            DiffBy::ClimbSurface => {
                let t = if f.cls == MCls::ClimbDown {
                    x.get(&f.destination).or(x.get(&f.source))
                } else {
                    target
                };
                let base = t
                    .and_then(|t| CLIMB_TAGS.iter().find(|(k, _, _)| t.tags.contains(*k)))
                    .map_or(Difficulty::Average, |r| r.2);
                let wet = matches!(x.place.surface, MSurface::Ice | MSurface::Snow)
                    || x.place.rain_mm_h > 0.0;
                base.harder(i32::from(wet))
            }
            DiffBy::JumpMargin => match jump.map(|j| j.margin) {
                None => Difficulty::Average,
                Some(m) if m <= JUMP_MARGIN_EASY => Difficulty::Easy,
                Some(m) if m <= JUMP_MARGIN_AVERAGE => Difficulty::Average,
                Some(m) if m <= JUMP_MARGIN_HARD => Difficulty::Hard,
                Some(_) => Difficulty::VeryHard,
            },
            DiffBy::FordFlow => {
                let z = ford_zone(f, x);
                let depth = z.and_then(|z| z.depth_m).unwrap_or(x.place.water.depth_m);
                let flow = z.and_then(|z| z.flow_ms).unwrap_or(x.place.water.flow_ms);
                let hv = ford_hv(depth, flow, x.actor.mass_kg);
                let base = if hv <= FORD_HV_SAFE {
                    Difficulty::Routine
                } else if hv <= FORD_HV_LIMIT {
                    Difficulty::Average
                } else {
                    Difficulty::VeryHard
                };
                base.harder(i32::from(matches!(
                    x.place.footing,
                    MFooting::Poor | MFooting::Ice
                )))
            }
            DiffBy::WaterFlow => {
                let v = x.place.water.flow_ms;
                if v <= 0.3 {
                    Difficulty::Easy
                } else if v <= 0.8 {
                    Difficulty::Average
                } else if v <= 1.5 {
                    Difficulty::Hard
                } else if v <= 2.5 {
                    Difficulty::VeryHard
                } else {
                    Difficulty::Extreme
                }
            }
            DiffBy::Wind => {
                if x.place.wind_ms >= WIND_EXTREME_MS {
                    Difficulty::Extreme
                } else if x.place.wind_ms >= WIND_HARD_MS {
                    Difficulty::Hard
                } else {
                    Difficulty::Average
                }
            }
            DiffBy::MountTemper => {
                let beast = if f.cls == MCls::Lead {
                    x.get(&f.patient)
                } else {
                    x.get(&f.instrument).or_else(|| x.get(&x.actor.riding))
                };
                match beast {
                    Some(b) if b.kind == EntKind::Person => Difficulty::Routine,
                    Some(b) => match b.temper {
                        Some(Temper::Tame) => Difficulty::Easy,
                        Some(Temper::Known) => Difficulty::Routine,
                        Some(Temper::Wild) => Difficulty::Extreme,
                        Some(Temper::Afraid) => Difficulty::VeryHard,
                        Some(Temper::Hurt) => Difficulty::Hard,
                        None => Difficulty::Extreme,
                    },
                    None => Difficulty::Extreme,
                }
            }
        };
    }
    let mut extra = 0;
    if x.place.lux.is_some_and(|l| l < 1.0) && f.cls != MCls::Sneak {
        extra += 1;
    }
    if f.cls == MCls::Sneak && matches!(x.place.surface, MSurface::Snow | MSurface::Ice)
        || (f.cls == MCls::Sneak && !x.place.land)
    {
        extra += 1;
    }
    if matches!(f.cls, MCls::Climb | MCls::Jump | MCls::ClimbDown)
        && x.actor.load_kg > 0.25 * x.actor.mass_kg
    {
        extra += 1;
    }
    Some(CheckSpec::plain(skill, d.harder(extra)))
}

/// [NEW] Load speed factor: unloaded 1.0, falling linearly to 0.5 at a load equal to body mass [unverified].
pub fn load_speed_factor(mass: f64, load: f64) -> f64 {
    if mass <= 0.0 {
        return 1.0;
    }
    (1.0 - 0.5 * (load / mass)).clamp(0.2, 1.0)
}

/// Mechanical power for pushing, W: MET x VO2_PER_MET x mass/1000 x O2_KJ_PER_L x 1000/60 x GROSS_EFF.
pub fn push_power_w(mass_kg: f64) -> f64 {
    PUSH_MET * VO2_PER_MET * mass_kg / 1000.0 * O2_KJ_PER_L * 1000.0 / 60.0 * GROSS_EFF
}

pub(in super::super) fn pace_move(
    f: &MFrame,
    x: &MFacts,
    c: &MClass,
    speed: f64,
    metres: Option<f64>,
    out: &mut MCost,
) {
    if speed <= 0.0 || !speed.is_finite() {
        out.refuse = Some(MReason::NoLegs);
        out.seconds = Some(x.step_s);
        return;
    }
    out.speed_ms = speed;
    match metres {
        None => {
            if f.manner == Some(MManner::Away) || f.source.is_some() || STEP_ON.contains(&f.cls) {
                out.metres = Some(speed * x.step_s);
                out.seconds = Some(x.step_s);
            } else {
                out.gap = Some(Gap::new("motion", &["dist_m"]));
            }
        }
        Some(m) => {
            out.metres = Some(m);
            let s = m / speed;
            out.seconds = Some(s);
            out.process = c.process && s > x.step_s;
        }
    }
}

pub(in super::super) fn body_params() -> &'static BodyParams {
    static P: std::sync::OnceLock<BodyParams> = std::sync::OnceLock::new();
    P.get_or_init(BodyParams::default)
}

/// The body crate's ground of a rates-table surface.
pub fn body_ground(s: MSurface) -> Ground {
    match s {
        MSurface::Floor => Ground::Floor,
        MSurface::Asphalt => Ground::Paved,
        MSurface::Road => Ground::Road,
        MSurface::Soil => Ground::Dirt,
        MSurface::Grass => Ground::Grass,
        MSurface::Mud => Ground::Mud,
        MSurface::Snow => Ground::Snow,
        MSurface::Ice => Ground::Ice,
        MSurface::Sand => Ground::Sand,
        MSurface::Bottom => Ground::Riverbed,
        MSurface::Stones => Ground::Rocks,
    }
}

/// The body crate's light mover view of the actor: a reference-age adult of the actor's height and mass;
/// a swimmer gets the towing swimmer's skill (body tow_swim_skill), else 0.
pub fn mover_view(a: &MActor) -> MoverView {
    let mut v = MoverView::light(VIEW_AGE, a.height_m, a.mass_kg);
    if a.abilities.contains(&Ability::Swim) {
        v.swim_skill = f64::from(body_params().cfg.tow_swim_skill);
    }
    v
}

/// Rise over run of the place slope (signed, uphill positive).
pub(in super::super) fn slope_of(x: &MFacts) -> f64 {
    math::tan(x.place.slope_deg.to_radians())
}

pub(in super::super) fn force_move(x: &MFacts, kg: f64, coef: f64, out: &mut MCost) -> Option<f64> {
    // s13 invariant 7: unset planet gravity is a Gap, as for jump and vehicles.
    let Some(g) = x.g else {
        out.gap = Some(Gap::new("planet", &["g"]));
        return None;
    };
    let th = x.place.slope_deg.abs().to_radians();
    let need = kg * g * (coef * math::cos(th) + math::sin(th).abs());
    let Some(maxf) = x.actor.max_force_n else {
        out.gap = Some(Gap::new("body", &["max_force_n"]));
        return None;
    };
    let can = PUSH_OF_MAX_FORCE * maxf;
    if need > can {
        out.refuse = Some(MReason::CantMove);
        out.seconds = Some(x.step_s);
        out.speed_ms = 0.0;
        return None;
    }
    let walk = x.actor.speeds.walk.unwrap_or(1.4);
    let p = push_power_w(x.actor.mass_kg);
    Some(if need > 0.0 { walk.min(p / need) } else { walk })
}
