//! Stub ports: predictable answers for tests and tools (the rules of the Python test fakes, s10 11).
//! They do not pretend to be physics; they make phase order, conflicts and state ops checkable.

use crate::ops::cond;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::body::{BodyEnv, Wound};
use we_contracts::fight::*;
use we_contracts::keys::{ConditionKey, DurationKey, MoveKey, SideId, WeaponKey, WoundId};
use we_contracts::scales::*;
use we_contracts::simple::SimpleValue;
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::rng::Stream;
use we_core::time::Instant;
use we_core::units::Compass;

/// Standard gravity, m/s2: turns a grip in kgf into newtons.
pub const G: f64 = 9.80665;

/// Configurable fake ports.
#[derive(Clone, Debug)]
pub struct StubPorts {
    pub weapons: BTreeMap<WeaponKey, WeaponRecord>,
    /// Grip of every body, kgf (adult reference 41).
    pub grip_kg: BTreeMap<ActorId, f64>,
    pub default_grip_kg: f64,
    /// start_turn move_m = sprint * round_s.
    pub sprint_m_s: f64,
    /// Locomotion port answer; None = gap (resolver falls back to the turn budget).
    pub move_speed: Option<f64>,
    /// Water east of this x (depth 1.5 m).
    pub water_x_min: Option<f64>,
    pub flow: Xy,
    pub swim_speed: f64,
    pub head_under: bool,
    /// observer -> other -> raw side; default front.
    pub sectors: BTreeMap<(ActorId, ActorId), RelRaw>,
    /// Morale per actor; default steady. 'morale_gap' = the port is missing.
    pub morale: BTreeMap<ActorId, MoraleResult>,
    pub morale_gap: bool,
    pub env_gap: bool,
    /// Observers who see nothing. They still hear a sound louder than the background.
    pub blind: BTreeSet<ActorId>,
    /// Shock save outcome per actor (default Holds).
    pub shock: BTreeMap<ActorId, ShockEffect>,
    /// Bodies that drown in water deeper than this when not swimming (effort < 'swim_met').
    pub drown_depth_m: Option<f64>,
    pub swim_met: f64,
    /// Species actions refused.
    pub deny: BTreeSet<String>,
    /// Fixed check roll (d100); None = keyed dice.
    pub fixed_roll: Option<u32>,
    /// strike_wound: hits whenever no defense is used; with a defense it misses (attack roll a success).
    pub wound_severity: u8,
    /// Body-env events env_advance reports per actor every moment (default none).
    pub env_events: BTreeMap<ActorId, Vec<BodyEnvEventKind>>,
    /// aid: (done, rolled degree) of an aid that halves the bleeding of every wound; None = an aid done
    /// without a check that stops the bleeding.
    pub aid_check: Option<(bool, Option<Degree>)>,
}

impl Default for StubPorts {
    fn default() -> Self {
        let fist = WeaponRecord {
            key: WeaponKey::new("fist").expect("valid"),
            skill: SkillId::MELEE,
            mass_kg: 2.5,
            speed_m_s: 8.0,
            contact_cm2: 25.0,
            reach_m: 0.7,
            range_m: None,
            kind: WoundKind::Blunt,
        };
        let mut weapons = BTreeMap::new();
        weapons.insert(fist.key.clone(), fist);
        for (k, m, v, c, r, kind) in [
            ("sword", 2.0, 12.0, 1.0, 1.4, WoundKind::Cut),
            ("spear", 2.5, 7.0, 0.5, 2.5, WoundKind::Pierce),
            ("teeth", 0.4, 6.0, 0.5, 0.5, WoundKind::Pierce),
        ] {
            let w = WeaponRecord {
                key: WeaponKey::new(k).expect("valid"),
                skill: SkillId::MELEE,
                mass_kg: m,
                speed_m_s: v,
                contact_cm2: c,
                reach_m: r,
                range_m: None,
                kind,
            };
            weapons.insert(w.key.clone(), w);
        }
        StubPorts {
            weapons,
            grip_kg: BTreeMap::new(),
            default_grip_kg: 41.0,
            sprint_m_s: 7.3,
            move_speed: None,
            water_x_min: None,
            flow: Xy::new(0.0, 0.0),
            swim_speed: 1.0,
            head_under: true,
            sectors: BTreeMap::new(),
            morale: BTreeMap::new(),
            morale_gap: false,
            env_gap: false,
            blind: BTreeSet::new(),
            shock: BTreeMap::new(),
            drown_depth_m: None,
            swim_met: 2.5,
            deny: BTreeSet::new(),
            fixed_roll: None,
            wound_severity: 2,
            env_events: BTreeMap::new(),
            aid_check: None,
        }
    }
}

impl StubPorts {
    fn grip(&self, a: ActorId) -> f64 {
        self.grip_kg
            .get(&a)
            .copied()
            .unwrap_or(self.default_grip_kg)
    }
    fn roll(&self, rng: Stream) -> u32 {
        self.fixed_roll.unwrap_or_else(|| rng.die("d100", 100))
    }
    fn degree(roll: u32, target: i32) -> Degree {
        let t = target.clamp(1, 99);
        let r = i32::try_from(roll).unwrap_or(100);
        if r <= t / 10 {
            Degree::Great
        } else if r <= t {
            Degree::Success
        } else if r >= 96 {
            Degree::Fumble
        } else {
            Degree::Failure
        }
    }
}

/// A sheet for tests: adult, 70 kg, 1.75 m.
pub fn sheet(a: ActorId) -> ActorSheet {
    ActorSheet {
        actor: a,
        age_years: 30.0,
        mass_kg: 70.0,
        height_m: 1.75,
        sex: None,
        conditions: BTreeMap::new(),
        wounds: vec![],
        blood_lost_l: 0.0,
        skills: BTreeMap::new(),
        body: BodyState::default(),
        state: None,
    }
}

/// A fight for tests: persons (`sheet`, 0.5 m wide, empty hands, facing north) at these points on these sides,
/// on good ground in daylight, with no sound levels. A test changes only the fields it needs.
pub fn fight_state(rows: &[(ActorId, Xy, SideId)]) -> FightState {
    let mut st = FightState {
        arena: FightArena::default(),
        bodies: BTreeMap::new(),
        info: BTreeMap::new(),
        sides: BTreeMap::new(),
        gear: BTreeMap::new(),
        items: BTreeMap::new(),
        grabbed: BTreeMap::new(),
        covers: BTreeMap::new(),
        formations: BTreeMap::new(),
        zones: BTreeMap::new(),
        env: FightEnv {
            lux: 500.0,
            footing: Footing::Good,
            situation: None,
            body: BodyEnv::default(),
            blow_db: None,
            ambient_db: None,
            gravity: we_core::units::G0,
        },
        status: BTreeMap::new(),
        forced: BTreeMap::new(),
        turns: BTreeMap::new(),
        rear: BTreeMap::new(),
        carried: vec![],
        moment: 0,
        aid_work: BTreeMap::new(),
        time_s: 0.0,
    };
    for (a, at, side) in rows {
        st.bodies.insert(*a, sheet(*a));
        st.info.insert(
            *a,
            CombatantInfo {
                kind: CombatantKind::Person,
                width_m: Some(0.5),
                species: None,
                natural_weapons: vec![],
                buoyancy_n: None,
                hungry: false,
                eats: BTreeSet::new(),
                species_card: None,
            },
        );
        st.sides.insert(*a, *side);
        st.gear.insert(
            *a,
            Gear {
                hands: vec![None, None],
                worn: vec![],
                carried: vec![],
            },
        );
        st.arena.pos.insert(*a, *at);
        st.arena.facing.insert(*a, Compass::new(0.0));
    }
    st
}

impl FightPorts for StubPorts {
    fn check(
        &self,
        sheet: &ActorSheet,
        skill: SkillId,
        rng: Stream,
        _d: Difficulty,
        _t: &SimpleValue,
        _env: &FightEnv,
        _adv: u32,
        _dis: u32,
        modifier: i32,
    ) -> Known<CheckResult> {
        let level = i32::from(sheet.skills.get(&skill).copied().unwrap_or(0));
        let target = 50 + level / 2 + modifier;
        let roll = self.roll(rng);
        Known::Value(CheckResult {
            target,
            roll,
            degree: Self::degree(roll, target),
            key: rng.key(),
        })
    }
    fn opposed(&self, a: &CheckResult, p: &CheckResult) -> Known<OpposedResult> {
        let won = a.degree.is_success()
            && (
                a.degree.value(),
                a.target - i32::try_from(a.roll).unwrap_or(0),
            ) > (
                p.degree.value(),
                p.target - i32::try_from(p.roll).unwrap_or(0),
            );
        Known::Value(OpposedResult {
            active_won: won,
            active: a.clone(),
            passive: p.clone(),
        })
    }
    fn force_vs_force(&self, a: &ActorSheet, b: &ActorSheet, _rng: Stream) -> Known<ForceContest> {
        let (fa, fb) = (self.grip(a.actor) * G, self.grip(b.actor) * G);
        // Stub: the stronger wins, ties go to the active side.
        Known::Value(ForceContest {
            a_wins: fa >= fb,
            force_a_n: fa,
            force_b_n: fb,
        })
    }
    fn save_shock(&self, sheet: &ActorSheet, _rng: Stream) -> Known<ShockEffect> {
        Known::Value(
            self.shock
                .get(&sheet.actor)
                .copied()
                .unwrap_or(ShockEffect::Holds),
        )
    }
    fn capacities(&self, _s: &ActorSheet) -> Known<Capacities> {
        Known::Value(Capacities {
            reaction: 1.0,
            strength: 1.0,
            agility: 1.0,
            endurance: 1.0,
            perception: 1.0,
        })
    }
    fn vital_status(&self, s: &ActorSheet) -> Known<VitalStatus> {
        let has = |k: &str| s.conditions.keys().any(|c| c.as_str() == k);
        Known::Value(if s.wounds.iter().any(|w| w.severity >= 5) {
            VitalStatus::Dead
        } else if has("ko") {
            VitalStatus::Unconscious
        } else if s.wounds.is_empty() {
            VitalStatus::Ok
        } else {
            VitalStatus::Wounded
        })
    }
    /// Stub: sight works unless the observer is blind or the signal occluded; a sound is heard when it
    /// is louder at the observer than the background (`we_checks::senses::DEFAULT_AMBIENT_DB` when none is given).
    fn passive_attention(
        &self,
        observer: &ActorSheet,
        signal: &FightSignal,
        _env: &FightEnv,
    ) -> Known<AttentionResult> {
        let seen = !signal.occluded && !self.blind.contains(&observer.actor);
        let heard = signal.source_db.is_some_and(|db| {
            we_checks::senses::sound_level_db(db, signal.distance_m)
                > signal
                    .ambient_db
                    .unwrap_or(we_checks::senses::DEFAULT_AMBIENT_DB)
        });
        Known::Value(AttentionResult {
            possible: seen || heard,
            score: 0.0,
        })
    }
    fn effective_force_n(&self, s: &ActorSheet) -> Known<f64> {
        Known::Value(self.grip(s.actor) * G)
    }
    fn start_turn(&self, _s: &ActorSheet, round_s: f64) -> Known<TurnBudget> {
        Known::Value(TurnBudget {
            action: 1,
            reaction: 1,
            move_m: we_core::math::round_to(self.sprint_m_s * round_s, 3),
        })
    }
    fn spend(&self, turn: &mut TurnBudget, what: TurnSpend, amount: f64) -> bool {
        match what {
            TurnSpend::Move => {
                if turn.move_m + 1e-12 < amount {
                    return false;
                }
                turn.move_m = we_core::math::round_to((turn.move_m - amount).max(0.0), 3);
                true
            }
            TurnSpend::Action | TurnSpend::Reaction => {
                let have = if what == TurnSpend::Action {
                    &mut turn.action
                } else {
                    &mut turn.reaction
                };
                let n = amount.round().max(0.0) as u8;
                if *have < n {
                    return false;
                }
                *have -= n;
                true
            }
        }
    }
    fn stand_up(&self, sheet: &mut ActorSheet, turn: &mut TurnBudget, _round_s: f64) -> Known<()> {
        sheet.conditions.retain(|k, _| k.as_str() != cond::PRONE);
        turn.move_m = we_core::math::round_to(turn.move_m / 2.0, 3);
        Known::Value(())
    }
    fn add_condition(
        &self,
        sheet: &mut ActorSheet,
        name: &ConditionKey,
        until_s: Option<f64>,
        level: u8,
    ) {
        sheet
            .conditions
            .insert(name.clone(), SheetCondition { level, until_s });
    }
    fn remove_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey) {
        sheet.conditions.remove(name);
    }
    fn weapon(&self, key: &WeaponKey) -> Known<WeaponRecord> {
        Known::from_option(self.weapons.get(key).cloned(), || {
            Gap::new("stub.weapon").about(key)
        })
    }
    fn strike_wound(
        &self,
        attacker: &ActorSheet,
        defender: &ActorSheet,
        spec: &StrikeSpec,
        rng: Stream,
        _env: &FightEnv,
    ) -> Known<StrikeResult> {
        let hit = spec.defense.is_none();
        let attack = CheckResult {
            target: 60,
            roll: 10,
            degree: Degree::Success,
            key: rng.key(),
        };
        let mut sheet = defender.clone();
        let mut wound = None;
        if hit {
            let kind = self
                .weapons
                .get(&spec.weapon)
                .map_or(WoundKind::Blunt, |w| w.kind);
            let mut w = Wound::new(
                WoundId(rng.u64("wound_id") >> 1),
                Some(BodyPart::Chest),
                kind,
                self.wound_severity,
                Instant::at_minute(0),
            );
            w.bleed_ml_min = 0.0;
            sheet.wounds.push(w.clone());
            wound = Some(w);
        }
        Known::Value(StrikeResult {
            hit,
            part: hit.then_some(BodyPart::Chest),
            wound,
            sheet,
            attack,
            defense: None,
            striker_wound: None,
            striker_sheet: attacker.clone(),
        })
    }
    fn aid(
        &self,
        _helper: &ActorSheet,
        patient: &ActorSheet,
        _kind: AidKind,
        _rng: Stream,
    ) -> Known<AidResult> {
        let mut s = patient.clone();
        let (done, degree, left) = self
            .aid_check
            .map_or((true, None, 0.0), |(done, degree)| (done, degree, 0.5));
        for w in &mut s.wounds {
            w.bleed_ml_min *= left;
        }
        Known::Value(AidResult {
            done,
            sheet: s,
            reason: None,
            degree,
        })
    }
    fn fall_wound(
        &self,
        _sheet: &ActorSheet,
        height_m: f64,
        gravity_ms2: f64,
        _surface: Surface,
        rng: Stream,
    ) -> Known<Option<Wound>> {
        let height_m = height_m * (gravity_ms2 / G);
        if height_m <= 0.5 {
            return Known::Value(None);
        }
        let sev = if height_m > 6.0 {
            4
        } else if height_m > 3.0 {
            3
        } else {
            1
        };
        Known::Value(Some(Wound::new(
            WoundId(rng.u64("fall_id") >> 1),
            Some(BodyPart::LeftLeg),
            WoundKind::Blunt,
            sev,
            Instant::at_minute(0),
        )))
    }
    fn step_seconds(&self, _kind: SceneKind) -> f64 {
        crate::stub::ROUND_S
    }
    fn duration_s(&self, _key: &DurationKey, _sheet: &ActorSheet) -> Known<f64> {
        Known::Value(1.0)
    }
    fn drag_plan(
        &self,
        carriers: &[ActorSheet],
        load: &DragLoad,
        env: &FightEnv,
    ) -> Known<DragResult> {
        let have: f64 = carriers.iter().map(|c| self.grip(c.actor) * G).sum();
        let need = (load.mass_kg * env.gravity - load.buoyancy_n.unwrap_or(0.0)) * 0.5;
        let speed = if have >= need {
            carriers.len() as f64
        } else {
            0.0
        };
        Known::Value(DragResult {
            speed_m_s: speed,
            force_n: have,
            need_n: need,
        })
    }
    fn hold(&self, sheet: &ActorSheet, _what: &HoldWhat) -> Known<f64> {
        Known::Value(self.grip(sheet.actor) * G)
    }
    /// Stub: it owns the breath of every body and counts the seconds without air, with no limit of its own:
    /// `drown_depth_m` alone drowns. The rest of the sheet stays as it is.
    fn env_advance(
        &self,
        sheet: &ActorSheet,
        place: &PlaceEnv,
        seconds: f64,
        _rng: Stream,
        effort_met: f64,
    ) -> Known<EnvStepResult> {
        if self.env_gap {
            return Known::Gap(Gap::new("stub.env_advance"));
        }
        let env = &place.body_env;
        let mut events = Vec::new();
        if place.statuses.contains(&FightStatus::Under) && env.depth_m == Some(0.0) {
            events.push(we_contracts::body::BodyEnvEvent {
                kind: BodyEnvEventKind::Surfaced,
                cause: None,
                at_s: 0.0,
            });
        }
        if let (Some(dd), Some(d)) = (self.drown_depth_m, env.depth_m) {
            if d >= dd && effort_met < self.swim_met {
                events.push(we_contracts::body::BodyEnvEvent {
                    kind: BodyEnvEventKind::Drowned,
                    cause: None,
                    at_s: 0.0,
                });
            }
        }
        for k in self.env_events.get(&sheet.actor).into_iter().flatten() {
            events.push(we_contracts::body::BodyEnvEvent {
                kind: *k,
                cause: None,
                at_s: 0.0,
            });
        }
        let mut sheet = sheet.clone();
        sheet.body.breath_held_s = (place.airway != Airway::Open)
            .then(|| sheet.body.breath_held_s.unwrap_or(0.0) + seconds);
        Known::Value(EnvStepResult { sheet, events })
    }
    fn water_at(&self, _env: &FightEnv, pos: Xy) -> Option<FightWater> {
        let edge = self.water_x_min?;
        (pos.x >= edge).then_some(FightWater {
            depth_m: 1.5,
            flow_m_s: self.flow,
            undirected_ms: None,
        })
    }
    fn swim_speed_m_s(&self, _s: &ActorSheet, _w: &FightWater) -> Known<f64> {
        Known::Value(self.swim_speed)
    }
    fn head_under(&self, _s: &ActorSheet, _w: &FightWater, _p: Posture) -> Known<bool> {
        Known::Value(self.head_under)
    }
    fn move_speed_m_s(&self, _s: &ActorSheet, _mode: MoveMode) -> Known<f64> {
        Known::from_option(self.move_speed, || Gap::new("stub.locomotion"))
    }
    fn rel_angle(&self, _arena: &FightArena, observer: ActorId, other: ActorId) -> Option<RelRaw> {
        Some(
            self.sectors
                .get(&(observer, other))
                .copied()
                .unwrap_or(RelRaw::Front),
        )
    }
    fn distance(&self, arena: &FightArena, a: ActorId, b: ActorId) -> Option<f64> {
        Some(arena.pos.get(&a)?.dist(*arena.pos.get(&b)?))
    }
    fn morale(
        &self,
        _state: &FightState,
        actor: ActorId,
        _events: &[FightEvent],
        _rng: Stream,
    ) -> Known<MoraleResult> {
        if self.morale_gap {
            return Known::Gap(Gap::new("stub.morale"));
        }
        Known::Value(self.morale.get(&actor).cloned().unwrap_or(MoraleResult {
            effect: FearState::Steady,
            until_s: None,
        }))
    }
    fn species_can(
        &self,
        _info: &CombatantInfo,
        action: &MoveKey,
        _age: f64,
    ) -> (bool, Option<we_contracts::actions::CodeKey>) {
        (!self.deny.contains(action.as_str()), None)
    }
    fn natural_weapons(&self, info: &CombatantInfo, _s: &ActorSheet) -> Vec<WeaponRecord> {
        info.natural_weapons
            .iter()
            .map(|k| self.weapons.get(k).cloned())
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default()
    }
}

/// Default round of the stubs, s.
pub const ROUND_S: f64 = we_contracts::fight::ROUND_S;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::MoveKind;
    use crate::ctx::FightCtx;
    use crate::resolve::{resolve_moment, MomentResult};
    use we_core::id::{PersonId, WorldSeed};

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    #[test]
    fn a_diver_holds_the_breath_and_comes_up_by_a_float_move() {
        let ports = StubPorts {
            water_x_min: Some(-1.0),
            ..StubPorts::default()
        };
        let st = fight_state(&[
            (p(1), Xy::new(0.0, 0.0), SideId(1)),
            (p(2), Xy::new(20.0, 0.0), SideId(2)),
        ]);
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), ROUND_S);
        let go = |st: &FightState, k: Option<MoveKind>| {
            let moves = k
                .map(|k| {
                    (
                        p(1),
                        Move {
                            actor: p(1),
                            key: k.move_key(),
                            target: None,
                            target_kind: TargetKind::None,
                        },
                    )
                })
                .into_iter()
                .collect();
            resolve_moment(st, &moves, &ctx, &ports).expect("resolves")
        };
        let surfaced = |r: &MomentResult| {
            r.events
                .iter()
                .filter(|e| e.code.as_str() == "surfaced" && e.actor == Some(p(1)))
                .count()
        };
        let breath = |r: &MomentResult| r.state.bodies[&p(1)].body.breath_held_s;
        // down, and still down without a move: the breath runs on
        let mut r = go(&st, Some(MoveKind::Dive));
        for held in [ROUND_S, 2.0 * ROUND_S] {
            assert!(
                r.state.has_status(p(1), FightStatus::Under),
                "{:?}",
                r.events
            );
            assert_eq!(
                (surfaced(&r), breath(&r)),
                (0, Some(held)),
                "{:?}",
                r.events
            );
            r = go(&r.state, None);
        }
        let up = go(&r.state, Some(MoveKind::Float));
        assert_eq!(surfaced(&up), 1, "{:?}", up.events);
        assert!(!up.state.has_status(p(1), FightStatus::Under));
        assert_eq!(breath(&go(&up.state, None)), None, "it breathes again");
    }

    #[test]
    fn the_stub_counts_the_breath_only_while_the_airway_is_shut() {
        let ports = StubPorts::default();
        let held = |airway: Airway| {
            let mut s = sheet(p(1));
            s.body.breath_held_s = Some(4.0);
            let place = PlaceEnv {
                airway,
                ..PlaceEnv::default()
            };
            ports
                .env_advance(&s, &place, 3.0, Stream::root(WorldSeed(1)), 1.0)
                .value()
                .expect("a value")
                .sheet
                .body
                .breath_held_s
        };
        assert_eq!(
            [Airway::Water, Airway::Compressed, Airway::Open].map(held),
            [Some(7.0), Some(7.0), None]
        );
    }

    #[test]
    fn a_blind_observer_still_hears_a_loud_blow() {
        let ports = StubPorts {
            blind: [p(1)].into(),
            ..StubPorts::default()
        };
        let env = fight_state(&[]).env;
        let notices = |n: u64, occluded: bool, source_db: Option<f64>| {
            let signal = FightSignal {
                distance_m: 1.0,
                size_m: 1.7,
                occluded,
                source_db,
                ambient_db: None,
            };
            ports
                .passive_attention(&sheet(p(n)), &signal, &env)
                .value()
                .expect("a value")
                .possible
        };
        // in plain sight: only the one who sees notices a silent blow
        assert!(!notices(1, false, None) && notices(2, false, None));
        // from behind: nobody notices a silent one, both hear a loud one
        assert!(!notices(1, true, None) && !notices(2, true, None));
        assert!(notices(1, true, Some(90.0)) && notices(2, true, Some(90.0)));
    }
}
