//! Inputs of one moment besides the state and the moves: dice, moment length, percept oracle and tunables.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::fight::{FightPorts, FightState};
use we_contracts::keys::ZoneId;
use we_core::id::ActorId;
use we_core::rng::Stream;

/// Tunables (s10 10 'FightParams'): every unsourced constant lives here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FightParams {
    /// Reaction time of a healthy reference adult, ms; reaction_ms = base / capacity.reaction. // [unverified]
    pub base_reaction_ms: f64,
    /// \[NEW\] Effort (MET) handed to env_advance by what the body did this moment. // [unverified]
    pub met_still: f64,
    pub met_guard: f64,
    pub met_fight: f64,
    pub met_walk: f64,
    pub met_run: f64,
    pub met_swim: f64,
    pub met_float: f64,
    /// \[NEW\] Default controller: surrender when alone, wounded and facing at least this many enemies.
    pub surrender_enemies: usize,
}

impl Default for FightParams {
    fn default() -> Self {
        FightParams {
            base_reaction_ms: 250.0, // [unverified] simple visual reaction of an adult
            met_still: 1.3,          // [unverified] Ainsworth compendium: standing quietly
            met_guard: 3.0,          // [unverified]
            met_fight: 8.0,          // [unverified] Ainsworth: boxing/wrestling ~ 6-12
            met_walk: 3.5,           // [unverified]
            met_run: 10.0,           // [unverified]
            met_swim: 8.0,           // [unverified]
            met_float: 3.0,          // [unverified] treading water, light
            surrender_enemies: 2,
        }
    }
}

/// A percept oracle: does 'observer' perceive 'other' now (scene rule: sight percept other than none, or touch;
/// hearing alone is not enough).
pub type Percepts<'a> = &'a dyn Fn(ActorId, ActorId) -> bool;

/// \[NEW\] What the fighters are to each other beyond their sides: who is close to whom, who came in only to help, and
/// who has laid hands on whom. Empty = the sides alone tell it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bonds {
    /// How close the second is to the first, 0..1; absent = not at all.
    pub close: BTreeMap<(ActorId, ActorId), f64>,
    /// Who stepped in for somebody attacked: he has no quarrel with those who attack nobody.
    pub helpers: BTreeSet<ActorId>,
    /// (Who, whom) of every attack of the scene, defence and help included.
    pub begun: BTreeSet<(ActorId, ActorId)>,
    /// Those of them that answered no attack.
    pub wrongs: BTreeSet<(ActorId, ActorId)>,
}

impl Bonds {
    pub fn closeness(&self, a: ActorId, b: ActorId) -> f64 {
        self.close.get(&(a, b)).copied().unwrap_or(0.0)
    }
    /// Whether `a` holds `b` for a foe: of another side, and he attacked `a`, or `a` went for him, or, where one of
    /// the two came in only to help, he attacked somebody of `a`'s side. Two who both have the fight for their own are
    /// foes by their sides.
    pub fn foe(&self, st: &FightState, a: ActorId, b: ActorId) -> bool {
        let (Some(sa), Some(sb)) = (st.sides.get(&a), st.sides.get(&b)) else {
            return false;
        };
        if a == b || sa == sb {
            return false;
        }
        if self.begun.contains(&(b, a)) || self.wrongs.contains(&(a, b)) {
            return true;
        }
        let on_mine = |set: &BTreeSet<(ActorId, ActorId)>| {
            set.iter()
                .any(|(by, on)| *by == b && st.sides.get(on) == Some(sa))
        };
        if self.helpers.contains(&a) {
            on_mine(&self.wrongs)
        } else if self.helpers.contains(&b) {
            on_mine(&self.begun)
        } else {
            true
        }
    }
}

/// Everything a moment needs besides state and moves.
#[derive(Clone)]
pub struct FightCtx<'a> {
    /// The fight's dice stream; every key is '("fight", tag, moment, ids...)' under it.
    pub rng: Stream,
    /// Moment length, s (C5: never assumed; usually 'ports.step_seconds(SceneKind::Fight)').
    pub step_s: f64,
    pub percepts: Option<Percepts<'a>>,
    /// \[NEW\] Side of the square a fight between walls has, m, its corner at 0,0; None = open ground, where nothing
    /// stops who goes.
    pub walls_m: Option<f64>,
    /// \[NEW\] What it costs a fighter to get through an exit, s: the door he has to open or unlock. No entry = it stands
    /// open; None = it is shut to him.
    pub exit_s: BTreeMap<(ActorId, ZoneId), Option<f64>>,
    pub bonds: Bonds,
    /// \[NEW\] In the last moment nobody made a move against anybody (`MomentResult.quiet`). False = there was none yet.
    pub quiet: bool,
    /// \[NEW\] Who does nothing in this moment, though he could: held, he does not struggle.
    pub still: BTreeSet<ActorId>,
    pub params: FightParams,
}

impl<'a> FightCtx<'a> {
    pub fn new(rng: Stream, step_s: f64) -> FightCtx<'a> {
        FightCtx {
            rng,
            step_s,
            percepts: None,
            walls_m: None,
            exit_s: BTreeMap::new(),
            bonds: Bonds::default(),
            quiet: false,
            still: BTreeSet::new(),
            params: FightParams::default(),
        }
    }
    pub fn with_percepts(mut self, f: Percepts<'a>) -> FightCtx<'a> {
        self.percepts = Some(f);
        self
    }
    /// \[NEW\] Seconds `a` needs to get the exit `z` open; None = it is shut to him.
    pub fn exit_cost(&self, a: ActorId, z: ZoneId) -> Option<f64> {
        self.exit_s.get(&(a, z)).copied().unwrap_or(Some(0.0))
    }
}

/// Ports plus context plus the current moment number: what every rule function receives.
#[derive(Clone, Copy)]
pub struct Cx<'a> {
    pub p: &'a dyn FightPorts,
    pub ctx: &'a FightCtx<'a>,
    pub m: u32,
}

impl<'a> Cx<'a> {
    /// Keyed stream '("fight", parts...)' of this fight.
    pub fn key(&self, parts: impl we_core::rng::KeyPart) -> Stream {
        self.ctx.rng.sub("fight").sub(parts)
    }
    /// A d100 roll under a key.
    pub fn d100(&self, parts: impl we_core::rng::KeyPart) -> u32 {
        self.key(parts).die("d100", 100)
    }
}
