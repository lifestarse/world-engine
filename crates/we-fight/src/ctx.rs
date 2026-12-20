//! Inputs of one moment besides the state and the moves: dice, moment length, percept oracle, arena extras
//! the contract does not carry, and tunables.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::fight::FightPorts;
use we_contracts::keys::{SpeciesId, WeaponKey};
use we_core::id::ActorId;
use we_core::rng::Stream;

/// What a beast eats (s10 5.11 'eats').
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Prey {
    /// Persons ("Sapient" in the Python diet lists).
    Sapient,
    Species(SpeciesId),
}

/// Hunger and diet of a beast (the contract's CombatantInfo has no such fields; s10 2.8 FighterInfo had).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BeastDrive {
    pub hungry: bool,
    pub eats: BTreeSet<Prey>,
}

/// \[NEW\] A missile weapon's ranges (the contract's WeaponRecord has no range field; requests/we-fight.md 8).
/// The record's reach_m is the longest strike distance; 'range_m' is the effective range the kernel
/// penalises beyond. A ranged weapon does not engage: free strikes and breach lines use arm reach.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangedSpec {
    pub range_m: f64,
    pub max_range_m: f64,
}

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
    /// \[NEW\] Disadvantage of a missile shot at a foe within the shooter's arm reach. // [unverified]
    pub point_blank_disadvantage: u32,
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
            point_blank_disadvantage: 1,
        }
    }
}

/// A percept oracle: does 'observer' perceive 'other' now (scene rule: sight percept other than none, or touch;
/// hearing alone is not enough).
pub type Percepts<'a> = &'a dyn Fn(ActorId, ActorId) -> bool;

/// Everything a moment needs besides state and moves.
#[derive(Clone)]
pub struct FightCtx<'a> {
    /// The fight's dice stream; every key is '("fight", tag, moment, ids...)' under it.
    pub rng: Stream,
    /// Moment length, s (C5: never assumed; usually 'ports.step_seconds(SceneKind::Fight)').
    pub step_s: f64,
    pub percepts: Option<Percepts<'a>>,
    pub beasts: BTreeMap<ActorId, BeastDrive>,
    pub params: FightParams,
    /// \[NEW\] Missile weapons by key (see RangedSpec); missing = melee.
    pub ranged: BTreeMap<WeaponKey, RangedSpec>,
}

impl<'a> FightCtx<'a> {
    pub fn new(rng: Stream, step_s: f64) -> FightCtx<'a> {
        FightCtx {
            rng,
            step_s,
            percepts: None,
            beasts: BTreeMap::new(),
            params: FightParams::default(),
            ranged: BTreeMap::new(),
        }
    }
    pub fn with_percepts(mut self, f: Percepts<'a>) -> FightCtx<'a> {
        self.percepts = Some(f);
        self
    }
    pub fn with_ranged(mut self, r: BTreeMap<WeaponKey, RangedSpec>) -> FightCtx<'a> {
        self.ranged.extend(r);
        self
    }
    pub fn with_beast(mut self, a: ActorId, d: BeastDrive) -> FightCtx<'a> {
        self.beasts.insert(a, d);
        self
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
