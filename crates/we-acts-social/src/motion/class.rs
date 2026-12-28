//! The motion class table, fall keys of surfaces, strengths of traces, and builders of actors, entities, facts and frames.

use super::*;

impl MSurface {
    /// Fall-injury stop-distance key of the body crate.
    pub fn fall_key(self, indoors: bool) -> &'static str {
        match self {
            MSurface::Mud | MSurface::Soil | MSurface::Grass => "soil",
            MSurface::Snow => "snow",
            MSurface::Ice | MSurface::Stones | MSurface::Asphalt | MSurface::Road => "rock",
            MSurface::Sand | MSurface::Bottom => "sand",
            MSurface::Floor => {
                if indoors {
                    "wood"
                } else {
                    "soil"
                }
            }
        }
    }
}

impl MTrace {
    pub fn strength(self) -> f64 {
        match self {
            MTrace::Footprints | MTrace::Landing => 0.5,
            MTrace::FootprintsDeep | MTrace::RollTrack => 0.7,
            MTrace::FootprintsLight => 0.25,
            MTrace::CrawlMarks | MTrace::WetPrints => 0.6,
            MTrace::Scuffs | MTrace::Wake => 0.3,
            MTrace::DragFurrow => 0.9,
            MTrace::DragMarks | MTrace::Hoofprints => 0.8,
            MTrace::WheelRuts => 1.0,
        }
    }
}

pub(super) fn mbase(cls: MCls) -> MClass {
    MClass {
        cls,
        delegate: &[],
        legs: false,
        awake: true,
        limbs_any: false,
        hands: 0,
        ability: None,
        land: None,
        not_lying: false,
        riding: false,
        elevated: false,
        patient: false,
        sees_patient: false,
        reach_patient: false,
        patient_tags_any: &[],
        target_tags_any: &[],
        dest_tags_any: &[],
        patient_in_source: false,
        mount: false,
        vehicle: None,
        draft: false,
        boat_in_water: false,
        boat_tags_any: &[],
        water_path: false,
        wind: false,
        pace: PaceKind::Delegate,
        met: Met::Walk,
        skill: None,
        difficulty: None,
        diff_by: None,
        trace: None,
        process: false,
        loud: 1,
        stealth: false,
        low: false,
        prims: &[Prim::MoveSelf],
        verbnet: "",
    }
}

/// The motion class table (classes.json embedded).
pub fn class(cls: MCls) -> MClass {
    use MCls as C;
    use Subsystem as S;
    let mut c = mbase(cls);
    match cls {
        C::Walk => {
            c.delegate = &[
                (DelKey::Place, S::SceneGraph, "go"),
                (DelKey::WorldPlace, S::Travel, "travel"),
                (DelKey::Toward, S::Body, "approach"),
                (DelKey::Away, S::Body, "retreat"),
            ];
            c.legs = true;
            c.land = Some(true);
            c.pace = PaceKind::Loco;
            c.trace = Some(MTrace::Footprints);
            c.verbnet = "run-51.3.2";
        }
        C::Run => {
            c.delegate = &[(DelKey::Any, S::Body, "run")];
            c.legs = true;
            c.land = Some(true);
            c.ability = Some(Ability::Run);
            c.pace = PaceKind::Loco;
            c.met = Met::Run9_7;
            c.skill = ATH;
            c.difficulty = Some(Difficulty::Easy);
            c.trace = Some(MTrace::FootprintsDeep);
            c.loud = 2;
            c.verbnet = "run-51.3.2";
        }
        C::Approach | C::Retreat => {
            c.delegate = if cls == C::Approach {
                &[(DelKey::Any, S::Body, "approach")]
            } else {
                &[(DelKey::Any, S::Body, "retreat")]
            };
            c.legs = true;
            c.land = Some(true);
            c.pace = PaceKind::Loco;
            c.trace = Some(MTrace::Footprints);
            c.verbnet = "escape-51.1";
        }
        C::Travel => {
            c.delegate = &[(DelKey::Any, S::Travel, "travel")];
            c.met = Met::Sedentary;
            c.verbnet = "vehicle-51.4.1";
        }
        C::Swim | C::Dive => {
            c.delegate = if cls == C::Swim {
                &[(DelKey::Any, S::Body, "swim")]
            } else {
                &[(DelKey::Any, S::Body, "dive")]
            };
            c.land = Some(false);
            c.ability = Some(Ability::Swim);
            c.met = Met::Swim;
            c.loud = if cls == C::Dive { 2 } else { 1 };
            c.verbnet = "swim-51.3.2";
        }
        C::ClimbOver => {
            c.delegate = &[(DelKey::Any, S::Body, "climb_over")];
            c.hands = 2;
            c.legs = true;
            c.met = Met::ArmWork;
            c.skill = Some(SkillId::CLIMBING);
            c.trace = Some(MTrace::Scuffs);
            c.verbnet = "escape-51.1";
        }
        C::Carry => {
            c.delegate = &[(DelKey::Any, S::Body, "carry")];
            c.hands = 1;
            c.legs = true;
            c.prims = &[Prim::Grasp, Prim::Carry, Prim::MoveSelf];
            c.met = Met::Carry;
            c.trace = Some(MTrace::FootprintsDeep);
            c.verbnet = "carry-11.4";
        }
        C::PullOut => {
            c.delegate = &[(DelKey::Any, S::Body, "pull_out")];
            c.hands = 1;
            c.met = Met::PullOut;
            c.trace = Some(MTrace::DragMarks);
            c.loud = 2;
            c.verbnet = "remove-10.1";
        }
        C::Sidestep | C::Turn | C::Crouch => {
            c.delegate = match cls {
                C::Sidestep => &[(DelKey::Any, S::Body, "sidestep")],
                C::Turn => &[(DelKey::Any, S::Body, "turn")],
                _ => &[(DelKey::Any, S::Body, "crouch")],
            };
            c.trace = if cls == C::Sidestep {
                Some(MTrace::Scuffs)
            } else {
                None
            };
            c.loud = if cls == C::Sidestep { 1 } else { 0 };
            c.prims = if cls == C::Sidestep {
                &[Prim::MoveSelf]
            } else {
                &[Prim::Posture]
            };
            c.verbnet = "body_internal_motion-49";
        }
        C::Crawl => {
            c.land = Some(true);
            c.limbs_any = true;
            c.pace = PaceKind::Crawl;
            // Walk 4.8 proxy: the Compendium has no crawl code; army crawl 5-8 MET.
            c.met = Met::Walk4_8;
            c.trace = Some(MTrace::CrawlMarks);
            c.process = true;
            c.low = true;
            c.prims = &[Prim::Posture, Prim::MoveSelf];
            c.verbnet = "run-51.3.2";
        }
        C::Sneak => {
            c.legs = true;
            c.land = Some(true);
            c.pace = PaceKind::Sneak;
            c.met = Met::Walk3_2;
            c.skill = Some(SkillId::STEALTH);
            c.difficulty = Some(Difficulty::Average);
            c.trace = Some(MTrace::FootprintsLight);
            c.process = true;
            c.loud = 0;
            c.stealth = true;
            c.verbnet = "run-51.3.2";
        }
        C::Climb | C::ClimbDown => {
            c.hands = 2;
            c.land = if cls == C::Climb { Some(true) } else { None };
            if cls == C::Climb {
                c.target_tags_any = &["climbable", "tree", "ladder", "rope", "rock", "wall", "ice"];
            } else {
                c.elevated = true;
            }
            c.pace = PaceKind::Climb;
            // Carry-up proxies (Compendium 2011 #15535 rock climbing 8.0 MET).
            c.met = if cls == C::Climb {
                Met::CarryUp11
            } else {
                Met::CarryUp7
            };
            c.skill = Some(SkillId::CLIMBING);
            c.diff_by = Some(DiffBy::ClimbSurface);
            c.trace = Some(MTrace::Scuffs);
            c.process = true;
            c.prims = &[Prim::Grasp, Prim::MoveSelf, Prim::Release];
            c.verbnet = "run-51.3.2";
        }
        C::Jump => {
            c.legs = true;
            c.not_lying = true;
            c.land = Some(true);
            c.pace = PaceKind::Jump;
            c.met = Met::Run22_5;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::JumpMargin);
            c.trace = Some(MTrace::Landing);
            c.loud = 2;
            c.prims = &[Prim::ExertForce, Prim::MoveSelf];
            c.verbnet = "run-51.3.2";
        }
        C::Ford => {
            c.legs = true;
            c.water_path = true;
            c.pace = PaceKind::Wade;
            c.met = Met::Ford;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::FordFlow);
            c.trace = Some(MTrace::WetPrints);
            c.process = true;
            c.loud = 2;
            c.verbnet = "run-51.3.2";
        }
        C::Drag | C::Roll | C::Push => {
            c.hands = 1;
            c.legs = true;
            c.patient = true;
            c.pace = match cls {
                C::Drag => PaceKind::Drag,
                C::Roll => PaceKind::Roll,
                _ => PaceKind::Push,
            };
            if cls == C::Roll {
                c.patient_tags_any = &["round", "wheeled", "barrel", "log", "wheel"];
            }
            if cls == C::Push {
                c.delegate = &[(DelKey::Person, S::Body, "push")];
            }
            c.met = Met::Drag;
            c.trace = Some(if cls == C::Roll {
                MTrace::RollTrack
            } else {
                MTrace::DragFurrow
            });
            c.process = true;
            c.loud = 2;
            // What is dragged is not lifted: the pull itself takes it along.
            c.prims = &[Prim::ExertForce, Prim::MoveSelf];
            c.verbnet = "carry-11.4";
        }
        C::Lift => {
            c.delegate = &[(DelKey::PickUp, S::Body, "pick_up")];
            c.hands = 1;
            c.patient = true;
            c.pace = PaceKind::Lift;
            c.met = Met::Lifting;
            c.prims = &[Prim::Grasp, Prim::ExertForce];
            c.verbnet = "put-9.1";
        }
        C::Load | C::Unload => {
            c.hands = 1;
            c.patient = true;
            if cls == C::Load {
                c.dest_tags_any = &["container", "vehicle", "boat", "cart", "pack"];
            } else {
                c.patient_in_source = true;
            }
            c.pace = PaceKind::Lift;
            c.met = Met::Lifting;
            c.prims = &[Prim::Grasp, Prim::Carry, Prim::Place];
            c.verbnet = "put-9.1";
        }
        C::Mount => {
            c.hands = 1;
            c.legs = true;
            c.mount = true;
            c.pace = PaceKind::Fixed;
            c.met = Met::ArmWork;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::MountTemper);
            c.prims = &[Prim::Grasp, Prim::MoveSelf, Prim::Posture];
            c.verbnet = "escape-51.1";
        }
        C::Dismount => {
            c.riding = true;
            c.pace = PaceKind::Fixed;
            c.met = Met::ArmWork;
            c.trace = Some(MTrace::Landing);
            c.prims = &[Prim::MoveSelf, Prim::Posture];
            c.verbnet = "escape-51.1";
        }
        C::Ride => {
            c.delegate = &[(DelKey::WorldPlace, S::Travel, "travel")];
            c.riding = true;
            c.pace = PaceKind::Mount;
            // Proxy; Compendium #15370 horse walking 3.8 MET.
            c.met = Met::ArmWork;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::MountTemper);
            c.trace = Some(MTrace::Hoofprints);
            c.process = true;
            c.loud = 2;
            c.prims = &[Prim::ControlCreature, Prim::MoveSelf];
            c.verbnet = "vehicle-51.4.1";
        }
        C::Drive => {
            c.delegate = &[(DelKey::WorldPlace, S::Travel, "travel")];
            c.hands = 1;
            c.vehicle = Some("cart");
            c.draft = true;
            c.land = Some(true);
            c.pace = PaceKind::Vehicle;
            c.met = Met::Sedentary;
            c.skill = Some(SkillId::CRAFT);
            c.difficulty = Some(Difficulty::Easy);
            c.trace = Some(MTrace::WheelRuts);
            c.process = true;
            c.loud = 3;
            c.prims = &[Prim::ControlCreature, Prim::MoveSelf];
            c.verbnet = "vehicle-51.4.1";
        }
        C::Row => {
            c.hands = 1;
            c.vehicle = Some("boat");
            c.boat_in_water = true;
            c.pace = PaceKind::Row;
            c.met = Met::Rowing;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::WaterFlow);
            c.trace = Some(MTrace::Wake);
            c.process = true;
            c.prims = &[Prim::Operate, Prim::MoveSelf];
            c.verbnet = "vehicle-51.4.1";
        }
        C::Sail => {
            c.hands = 1;
            c.vehicle = Some("boat");
            c.boat_in_water = true;
            c.boat_tags_any = &["sail"];
            c.wind = true;
            c.pace = PaceKind::Sail;
            c.met = Met::ArmWork;
            c.skill = Some(SkillId::CRAFT);
            c.diff_by = Some(DiffBy::Wind);
            c.trace = Some(MTrace::Wake);
            c.process = true;
            c.prims = &[Prim::Operate, Prim::MoveSelf];
            c.verbnet = "vehicle-51.4.1";
        }
        C::Lead => {
            c.delegate = &[(DelKey::Place, S::SceneGraph, "go")];
            c.legs = true;
            c.patient = true;
            c.reach_patient = true;
            c.pace = PaceKind::Lead;
            c.skill = ATH;
            c.diff_by = Some(DiffBy::MountTemper);
            c.trace = Some(MTrace::Footprints);
            c.process = true;
            c.prims = &[Prim::Grasp, Prim::ControlCreature, Prim::MoveSelf];
            c.verbnet = "bring-11.3";
        }
        C::Follow => {
            c.legs = true;
            c.patient = true;
            c.sees_patient = true;
            c.pace = PaceKind::Follow;
            c.trace = Some(MTrace::Footprints);
            c.process = true;
            c.prims = &[Prim::Perceive, Prim::MoveSelf, Prim::KeepDoing];
            c.verbnet = "chase-51.6";
        }
        C::Fly => {
            c.ability = Some(Ability::Fly);
            c.pace = PaceKind::Fly;
            c.met = Met::Run9_7;
            c.process = true;
            c.verbnet = "run-51.3.2";
        }
    }
    c
}

/// Delegated-only classes.
pub fn is_delegated(c: MCls) -> bool {
    class(c).pace == PaceKind::Delegate
        || matches!(c, MCls::Walk | MCls::Run | MCls::Approach | MCls::Retreat)
}

impl MActor {
    /// A reference adult human.
    pub fn human(id: ActorId) -> MActor {
        MActor {
            id,
            beast: false,
            alive: true,
            conscious: true,
            asleep: false,
            posture: Posture::Stand,
            hands: 2,
            hands_max: 2,
            hand_fn: 1.0,
            legs: true,
            mass_kg: 70.0,
            height_m: 1.75,
            load_kg: 0.0,
            riding: None,
            aboard: None,
            elevated_m: 0.0,
            in_water: false,
            wade_max_m: 1.2,
            one_hand_kg: 15.0,
            abilities: [Ability::Run, Ability::Swim].into_iter().collect(),
            holds_oar: false,
            fly_ms: None,
            speeds: Speeds {
                walk: Some(1.4),
                run: Some(2.7),
                crawl: Some(0.5),
                sprint: Some(7.0),
            },
            max_force_n: Some(400.0),
            carry_limit_kg: Some(40.0),
        }
    }
}

impl Default for MPlace {
    fn default() -> Self {
        MPlace {
            land: true,
            indoors: false,
            surface: MSurface::Soil,
            slope_deg: 0.0,
            footing: MFooting::Good,
            lux: Some(1000.0),
            wind_ms: 0.0,
            rain_mm_h: 0.0,
            water: MWater::default(),
            room_m: 20.0,
            id: None,
            xy: None,
        }
    }
}

impl PEnt {
    pub fn new(kind: EntKind, id: Ent) -> PEnt {
        PEnt {
            kind,
            id,
            seen: true,
            dist_m: None,
            mass_kg: None,
            tags: BTreeSet::new(),
            height_m: None,
            gap_m: None,
            owner: None,
            temper: None,
            walk_ms: None,
            run_ms: None,
            depth_m: None,
            crossing_m: None,
            flow_ms: None,
            in_water: false,
            holder: None,
            draft: None,
            boat_ms: None,
        }
    }

    #[must_use]
    pub fn tag(mut self, t: &str) -> PEnt {
        self.tags.insert(t.to_string());
        self
    }

    #[must_use]
    pub fn at(mut self, d: f64) -> PEnt {
        self.dist_m = Some(d);
        self
    }

    #[must_use]
    pub fn mass(mut self, kg: f64) -> PEnt {
        self.mass_kg = Some(kg);
        self
    }

    pub(super) fn has_any(&self, tags: &[&str]) -> bool {
        tags.iter().any(|t| self.tags.contains(*t))
    }
}

impl MFacts {
    /// Facts of an actor alone. The gravity is unknown until the caller sets it from the planet.
    pub fn new(actor: MActor) -> MFacts {
        MFacts {
            actor,
            place: MPlace::default(),
            ents: BTreeMap::new(),
            step_s: 6.0,
            g: None,
            in_scene: true,
            process: None,
        }
    }

    pub fn with(mut self, e: PEnt) -> MFacts {
        self.ents.insert(e.id.clone(), e);
        self
    }

    pub(super) fn get(&self, e: &Option<Ent>) -> Option<&PEnt> {
        e.as_ref().and_then(|e| self.ents.get(e)).filter(|p| p.seen)
    }
}

impl MFrame {
    pub fn new(cls: MCls, actor: ActorId) -> MFrame {
        MFrame {
            cls,
            actor,
            patient: None,
            instrument: None,
            source: None,
            destination: None,
            place: None,
            manner: None,
            amount: None,
        }
    }

    #[must_use]
    pub fn patient(mut self, e: Ent) -> MFrame {
        self.patient = Some(e);
        self
    }

    #[must_use]
    pub fn dest(mut self, e: Ent) -> MFrame {
        self.destination = Some(e);
        self
    }

    #[must_use]
    pub fn inst(mut self, e: Ent) -> MFrame {
        self.instrument = Some(e);
        self
    }
}
