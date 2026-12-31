//! The fight ports over a scene, the opening of a fight, its ground and gear, a beast's hunger and who is senseless.

use super::*;

impl FightPorts for ScenePorts {
    fn check(
        &self,
        sheet: &ActorSheet,
        skill: SkillId,
        rng: Stream,
        difficulty: Difficulty,
        tool: &SimpleValue,
        env: &FightEnv,
        advantage: u32,
        disadvantage: u32,
        modifier: i32,
    ) -> Known<CheckResult> {
        self.kernel.check(
            sheet,
            skill,
            rng,
            difficulty,
            tool,
            env,
            advantage,
            disadvantage,
            modifier,
        )
    }
    fn opposed(&self, active: &CheckResult, passive: &CheckResult) -> Known<OpposedResult> {
        self.kernel.opposed(active, passive)
    }
    fn force_vs_force(&self, a: &ActorSheet, b: &ActorSheet, rng: Stream) -> Known<ForceContest> {
        self.kernel.force_vs_force(a, b, rng)
    }
    fn save_shock(&self, sheet: &ActorSheet, rng: Stream) -> Known<ShockEffect> {
        self.kernel.save_shock(sheet, rng)
    }
    fn capacities(&self, sheet: &ActorSheet) -> Known<Capacities> {
        self.kernel.capacities(sheet)
    }
    fn vital_status(&self, sheet: &ActorSheet) -> Known<VitalStatus> {
        self.kernel.vital_status(sheet)
    }
    fn passive_attention(
        &self,
        observer: &ActorSheet,
        signal: &FightSignal,
        env: &FightEnv,
    ) -> Known<AttentionResult> {
        self.kernel.passive_attention(observer, signal, env)
    }
    fn effective_force_n(&self, sheet: &ActorSheet) -> Known<f64> {
        self.kernel.effective_force_n(sheet)
    }
    fn start_turn(&self, sheet: &ActorSheet, round_s: f64) -> Known<TurnBudget> {
        let turn = self.kernel.start_turn(sheet, round_s);
        // One speed for the whole fight: what he runs in the moment is his budget of metres.
        match (turn, self.move_speed_m_s(sheet, MoveMode::Run)) {
            (Known::Value(mut t), Known::Value(v)) => {
                t.move_m = (v * round_s).max(0.0);
                Known::Value(t)
            }
            (turn, _) => turn,
        }
    }
    fn spend(&self, turn: &mut TurnBudget, what: TurnSpend, amount: f64) -> bool {
        self.kernel.spend(turn, what, amount)
    }
    fn stand_up(&self, sheet: &mut ActorSheet, turn: &mut TurnBudget, round_s: f64) -> Known<()> {
        let lying = we_fight::predicates::has_cond(sheet, cond::PRONE);
        // What he has not used of the metres of the moment; rising takes half of them (s02 stand_up).
        let share = match self.start_turn(sheet, round_s) {
            Known::Value(all) if all.move_m > 0.0 => (turn.move_m / all.move_m).clamp(0.0, 1.0),
            _ => 1.0,
        };
        let done = self.kernel.stand_up(sheet, turn, round_s);
        if lying && !we_fight::predicates::has_cond(sheet, cond::PRONE) {
            if let Known::Value(v) = self.move_speed_m_s(sheet, MoveMode::Run) {
                turn.move_m = ((share - 0.5) * v * round_s).max(0.0);
            }
        }
        done
    }
    fn add_condition(
        &self,
        sheet: &mut ActorSheet,
        name: &ConditionKey,
        until_s: Option<f64>,
        level: u8,
    ) {
        self.kernel.add_condition(sheet, name, until_s, level)
    }
    fn remove_condition(&self, sheet: &mut ActorSheet, name: &ConditionKey) {
        self.kernel.remove_condition(sheet, name)
    }
    fn weapon(&self, key: &WeaponKey) -> Known<WeaponRecord> {
        self.kernel.weapon(key)
    }
    fn strike_wound(
        &self,
        attacker: &ActorSheet,
        defender: &ActorSheet,
        spec: &StrikeSpec,
        rng: Stream,
        env: &FightEnv,
    ) -> Known<StrikeResult> {
        // the light of the flames differs from man to man: it comes in here, at the one who is struck
        let env = FightEnv {
            lux: self
                .light_at(defender.actor, Some(env.lux))
                .unwrap_or(env.lux),
            ..env.clone()
        };
        self.kernel
            .strike_wound(attacker, defender, spec, rng, &env)
    }
    /// The body's aid rule (requests/we-body.md 10), see `KernelPorts::aid`.
    fn aid(
        &self,
        helper: &ActorSheet,
        patient: &ActorSheet,
        kind: AidKind,
        rng: Stream,
    ) -> Known<AidResult> {
        self.kernel.aid(helper, patient, kind, rng)
    }
    fn fall_wound(
        &self,
        sheet: &ActorSheet,
        height_m: f64,
        gravity_ms2: f64,
        surface: Surface,
        rng: Stream,
    ) -> Known<Option<Wound>> {
        self.kernel
            .fall_wound(sheet, height_m, gravity_ms2, surface, rng)
    }
    /// C5: the scene's moment, never a constant.
    fn step_seconds(&self, _kind: SceneKind) -> f64 {
        self.kernel.round_s
    }
    fn duration_s(&self, key: &DurationKey, sheet: &ActorSheet) -> Known<f64> {
        // the dressing of a wound is work of the hands: the one timing of the body, for the hands of the helper
        let kind = match key.as_str() {
            "bandage" => we_body::timing::ActionKind::Bandage,
            "tourniquet" => we_body::timing::ActionKind::Tourniquet,
            _ => return self.kernel.duration_s(key, sheet),
        };
        let Ok(a) = we_fight::kernel::actor_of(sheet) else {
            return Known::Gap(Gap::new("fight.aid.helper_sheet"));
        };
        let view = we_body::timing::TimingView {
            fine_hands: we_checks::actor::capacities(&a).fine,
            ..we_body::timing::TimingView::reference(self.body)
        };
        Known::Value(we_body::timing::action_seconds(&kind, &view, self.body))
    }
    fn drag_plan(
        &self,
        carriers: &[ActorSheet],
        load: &DragLoad,
        env: &FightEnv,
    ) -> Known<DragResult> {
        self.kernel.drag_plan(carriers, load, env)
    }
    fn hold(&self, sheet: &ActorSheet, what: &HoldWhat) -> Known<f64> {
        self.kernel.hold(sheet, what)
    }
    fn env_advance(
        &self,
        sheet: &ActorSheet,
        place: &PlaceEnv,
        seconds: f64,
        rng: Stream,
        effort_met: f64,
    ) -> Known<EnvStepResult> {
        self.kernel
            .env_advance(sheet, place, seconds, rng, effort_met)
    }
    fn water_at(&self, _env: &FightEnv, pos: Xy) -> Option<FightWater> {
        self.water.at(pos)
    }
    /// The swim speed of the body (s06 3.6): wounds and effort are already in it.
    fn swim_speed_m_s(&self, sheet: &ActorSheet, _water: &FightWater) -> Known<f64> {
        match self.swim_ms.get(&sheet.actor) {
            Some(v) => Known::Value(*v),
            None => Known::Gap(we_core::gap::Gap::new("fight.swim_speed")),
        }
    }
    fn head_under(&self, sheet: &ActorSheet, water: &FightWater, posture: Posture) -> Known<bool> {
        self.kernel.head_under(sheet, water, posture)
    }
    /// w2 3.11: the locomotion speed (s06 3.6) on the fight's ground and in the light where he stands, with
    /// everything he has on him. The legs and the breath are those of the body (`SceneActor.mover`). The sheet knows what this
    /// moment did to him (a new wound, a tourniquet), the body knows its old wounds, hunger and spent
    /// effort, and both know the wounds he came with: of the two shares of the healthy speed he starts
    /// the moment with the lower holds, so nothing counts twice, and what the sheet loses after that
    /// slows him further. Without a body the sheet is all there is. The held, the unconscious and the
    /// dead do not move; the prone crawl. In the water he stands in he wades; from the swim depth on he
    /// swims in every gait (`swim_speed_m_s`).
    fn move_speed_m_s(&self, sheet: &ActorSheet, mode: MoveMode) -> Known<f64> {
        // a sheet the checks refuse: the kernel names the gap
        let Ok(a) = we_fight::kernel::actor_of(sheet) else {
            return self.kernel.move_speed_m_s(sheet, mode);
        };
        if we_checks::combat::effective_speed(&a) <= 0.0 {
            return Known::Value(0.0);
        }
        // A beast goes at the speed of its own body, as far as its wounds let it.
        if let Some((walk, run)) = self.beasts.get(&sheet.actor) {
            let lying = a.has(we_checks::actor::Condition::Prone);
            let water = self.at.get(&sheet.actor).and_then(|p| self.water.at(*p));
            let swim_m = self.body.cfg.swim_depth_frac * a.body.height_m;
            if let Some(w) = water.filter(|w| !lying && w.depth_m >= swim_m) {
                return self.swim_speed_m_s(sheet, &w);
            }
            let own = match mode {
                MoveMode::Walk => walk,
                MoveMode::Run | MoveMode::Sprint => run,
            };
            let crawl = if lying {
                we_body::locomotion::CRAWL_SHARE
            } else {
                1.0
            };
            return Known::Value(own * speed_share(&a).clamp(0.0, 1.0) * crawl);
        }
        let caps = we_checks::actor::capacities(&a);
        let healthy = we_checks::actor::Capacities::of_body(&a.body).speed;
        let (speed_cap, healthy_speed_cap, effort_speed) = match self.movers.get(&sheet.actor) {
            Some(b) => {
                let now = speed_share(&a);
                let start = self.sheet_share.get(&sheet.actor).copied().unwrap_or(now);
                let since = if start > 0.0 {
                    (now / start).min(1.0)
                } else {
                    0.0
                };
                (
                    b.speed_cap.min(b.healthy_speed_cap * start) * since,
                    b.healthy_speed_cap,
                    b.effort_speed,
                )
            }
            None => (caps.speed, healthy, 1.0),
        };
        let load_kg = self.load_kg.get(&sheet.actor).copied().unwrap_or(0.0);
        let pace = self.movers.get(&sheet.actor).map_or(1.0, |b| b.pace);
        let mover = MoverView {
            speed_cap,
            healthy_speed_cap,
            effort_speed,
            lying: a.has(we_checks::actor::Condition::Prone),
            agility: caps.agility,
            strength: caps.strength,
            load_frac: load_kg / a.body.mass_kg.max(1.0),
            pace,
            ..MoverView::light(sheet.age_years, a.body.height_m, a.body.mass_kg)
        };
        let water = self.at.get(&sheet.actor).and_then(|p| self.water.at(*p));
        if let Some(w) = water
            .as_ref()
            .filter(|w| !mover.lying && w.depth_m >= self.body.cfg.swim_depth_frac * mover.height_m)
        {
            return self.swim_speed_m_s(sheet, w);
        }
        let ground = MoveEnv {
            depth_m: water.map_or(0.0, |w| w.depth_m),
            lux: self.light_at(sheet.actor, self.ground.lux),
            ..self.ground.clone()
        };
        let gait = match mode {
            MoveMode::Walk => Gait::Walk,
            MoveMode::Run => Gait::Run,
            MoveMode::Sprint => Gait::Sprint,
        };
        Known::Value(speed_ms(&mover, gait, &ground, self.body))
    }
    fn rel_angle(&self, arena: &FightArena, observer: ActorId, other: ActorId) -> Option<RelRaw> {
        self.kernel.rel_angle(arena, observer, other)
    }
    fn distance(&self, arena: &FightArena, a: ActorId, b: ActorId) -> Option<f64> {
        self.kernel.distance(arena, a, b)
    }
    /// Morale (w2 3.11): events own_fell_near{count, of} (allies the fight's rows show fallen,
    /// those who fell late in its last moment, and those who fell outside the fight since then, each once),
    /// dark (light modifier < 0), water (standing
    /// in water), self_wounded{lethality} (worst wound of this moment by the body physics; one that
    /// threatens nothing, like a closed bruise, is no event), plus the space extras. A threat that stands frightens
    /// when it begins or grows (`news`); nothing new: no fear check. x = fear_intensity + fear_shift, clamped to 0..100; one composure save on the stream the
    /// fight gives (keyed by it per moment and actor). The fear left in him is a floor (`nerve_now`), also
    /// when the check cannot be made (`unmade_fear_check`: a gap that names the actor and the error). A
    /// creature (no person id) keeps the kernel rule.
    fn morale(
        &self,
        state: &FightState,
        actor: ActorId,
        events: &[FightEvent],
        rng: Stream,
    ) -> Known<MoraleResult> {
        let (Some(pid), Some(sheet)) = (actor.person(), state.bodies.get(&actor)) else {
            return match self.kernel.morale(state, actor, events, rng) {
                Known::Value(r) => {
                    let n = self.nerve_now(state, actor, r.effect > FearState::Steady);
                    self.answered(state, actor, n, r)
                }
                Known::Gap(g) => {
                    let g = if g.subject.is_some() {
                        g
                    } else {
                        g.about(actor)
                    };
                    let n = self.nerve_now(state, actor, false);
                    self.unmade_fear_check(state, actor, n, g)
                }
            };
        };
        let steady = MoraleResult {
            effect: FearState::Steady,
            until_s: None,
        };
        let hurt = sheet.wounds.len() > self.wounds_before.get(&actor).copied().unwrap_or(0);
        let found = self.morale_events(state, actor, sheet, events);
        // every person of the scene has traits: one without is not in it, and nobody knows his nerve
        let Some(tr) = self.traits.get(&actor).copied() else {
            let n = self.nerve_now(state, actor, hurt);
            if found.is_empty() {
                return self.answered(state, actor, n, steady);
            }
            let g = Gap::new("fight.morale.traits").about(actor);
            return self.unmade_fear_check(state, actor, n, g);
        };
        let (ev, felt) = self.news(actor, &tr, found);
        let n = self.nerve_now(state, actor, hurt || !ev.is_empty());
        // a check that was not made leaves the threat unanswered
        let unmade = |code: &'static str, e: &dyn std::fmt::Display| {
            let g = Gap::new(code).about(format!("{actor}:{e}"));
            self.unmade_fear_check(state, actor, n.clone(), g)
        };
        let answered = Nerve { felt, ..n.clone() };
        if ev.is_empty() {
            return self.answered(state, actor, answered, steady);
        }
        let perceived: Vec<PerceivedMoraleEvent> = ev
            .into_iter()
            .map(|kind| PerceivedMoraleEvent {
                perceiver: pid,
                kind,
            })
            .collect();
        let coh = self.cohesion.get(&actor).copied().unwrap_or(0.0);
        let stress = self.stress.get(&actor).copied().unwrap_or(0);
        let base = match fear_intensity(pid, &perceived, &tr, stress, coh, &self.morale) {
            Ok(x) => x,
            Err(e) => return unmade("fight.morale.intensity", &e),
        };
        let x = (base + self.shift.get(&actor).copied().unwrap_or(0.0)).clamp(0.0, 100.0);
        // a refused save says nothing about the fighter's nerve: unknown, not calm
        let effect = match composure_save(
            &self.kernel.judge,
            sheet,
            x,
            rng,
            &we_checks::dice::RollKey::from_raw(rng.key()),
        ) {
            Ok(effect) => effect,
            Err(SaveRefused::Sheet(e)) => return unmade("fight.morale.sheet", &e),
            Err(SaveRefused::Save(e)) => return unmade("fight.morale.save", &e),
        };
        let r = MoraleResult {
            effect,
            until_s: None,
        };
        self.answered(state, actor, answered, r)
    }
    fn species_can(
        &self,
        info: &CombatantInfo,
        action: &MoveKey,
        age_years: f64,
    ) -> (bool, Option<we_contracts::actions::CodeKey>) {
        // An infant neither stands nor lays hands on anybody. The sheet has the age in the years of a human body.
        let feet_or_hands = we_fight::catalog::MoveKind::of(action)
            .is_some_and(|k| !k.keeps_quiet() && !matches!(k, we_fight::catalog::MoveKind::Float));
        if info.kind == CombatantKind::Person
            && feet_or_hands
            && !we_body::locomotion::stands_at(age_years)
        {
            return (
                false,
                we_contracts::actions::CodeKey::new("species.too_young").ok(),
            );
        }
        self.kernel.species_can(info, action, age_years)
    }
    fn natural_weapons(&self, info: &CombatantInfo, sheet: &ActorSheet) -> Vec<WeaponRecord> {
        self.kernel.natural_weapons(info, sheet)
    }
}

/// \[NEW\] The body environment of the scene's fight: the light, slope and surface of the scene's
/// point (requests/we-body.md 2), with the gravity and the air pressure of the place; without an env
/// light and ground stay unknown. Air temperature, water, wind and radiant heat
/// are left out on purpose: they would switch on the fight kernel's thermal model next to the world's
/// own body tick.
pub(super) fn fight_body_env(s: &Scene) -> BodyEnv {
    let ground = s.env.as_ref().map(|e| &e.ground);
    BodyEnv {
        lux: s.lux(),
        slope_deg: ground.map(|g| g.slope_deg),
        surface: ground.map(|g| g.surface),
        gravity_ms2: Some(s.gravity),
        pressure_hpa: s.air_bar.map(|p| 1000.0 * p),
        ..BodyEnv::default()
    }
}

/// The ground and light the fighters move on (w2 3.11 "locomotion env"): the slope, surface and light of
/// the open fight's own env (`FightEnv.body`, brought up to the scene before every moment) or, before a
/// fight, those it would open with; dry ground indoors is a floor. The slope has no direction, so it slows
/// every way alike. The water is not here: it differs from place to place (`SceneWater`).
pub(super) fn fight_ground(s: &Scene) -> MoveEnv {
    let g = match &s.fight {
        Some(f) => MoveEnv::from_body_env(&f.env.body),
        None => MoveEnv::from_body_env(&fight_body_env(s)),
    };
    if s.indoors {
        g.on_floor()
    } else {
        g
    }
}

/// \[NEW\] What a fight in a scene without an env point does not know: the light and, outdoors, the ground
/// (it is fought on level dry earth; a floor is level whatever the weather).
pub(super) fn note_no_env(s: &mut Scene) {
    if s.env.is_some() {
        return;
    }
    s.gap(LinkId::Fight, "fight.no_lux", s.place);
    if !s.indoors {
        s.gap(LinkId::Fight, "fight.no_ground", s.place);
    }
}

/// Gives an actor with a side and a place his seat in the fight: position, facing, sheet, side and what he is.
/// None = he has no place or no side.
fn seat(st: &mut FightState, a: &crate::scene::SceneActor, minute: i64) -> Option<()> {
    let (side, pos) = (a.side?, a.pos?);
    st.arena.pos.insert(a.id, pos);
    st.arena.facing.insert(a.id, a.facing);
    st.bodies.insert(a.id, a.sheet.clone());
    st.sides.insert(a.id, side);
    let (kind, species, natural) = match &a.beast {
        Some(b) => (CombatantKind::Beast, b.species, natural_keys(a)),
        None => (
            CombatantKind::Person,
            a.species.as_ref().map(|x| x.profile.species_id),
            vec![],
        ),
    };
    let (hungry, eats) = beast_drive(a, minute);
    // a beast's record and a native species say what the body can do; the human body can do every move
    let species_card = a
        .beast
        .as_ref()
        .and_then(|b| b.card)
        .or(a.species.as_ref().map(|x| x.card));
    st.info.insert(
        a.id,
        CombatantInfo {
            kind,
            width_m: Some(geom::shoulder_m(a.height_m())),
            species,
            natural_weapons: natural,
            buoyancy_n: None,
            hungry,
            eats,
            species_card,
        },
    );
    Some(())
}

/// \[NEW\] Who lies as he comes into a fight is down in it. A sleeper and an infant lie by their bodies.
fn lay_down(a: &mut crate::scene::SceneActor) {
    if a.lying() {
        a.sheet.conditions.insert(
            we_fight::ops::ck(cond::PRONE),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }
}

/// \[NEW\] Puts an actor of the scene into the fight that is going on; those already fighting keep their state.
/// False: no fight, or he has no place or no side.
pub fn join_fight(s: &mut Scene, who: ActorId) -> bool {
    let Some(mut f) = s.fight.take() else {
        return false;
    };
    let minute = s.minute;
    if let Some(a) = s.actors.get_mut(&who) {
        lay_down(a);
    }
    let seated = s
        .actors
        .get(&who)
        .filter(|a| a.alive)
        .and_then(|a| seat(&mut f, a, minute))
        .is_some();
    s.fight = Some(f);
    if seated {
        sync_gear(s);
    }
    seated
}

/// \[NEW\] The exits of a room as places of its fight, under the ids of the exits: who gets to one is out. Under the
/// open sky the arena ends nowhere and has none.
pub fn exit_places(s: &Scene) -> BTreeMap<ZoneId, FightPlace> {
    if !s.indoors {
        return BTreeMap::new();
    }
    crate::formations::exits_of(s)
        .into_iter()
        .map(|e| {
            let place = FightPlace {
                pos: Xy::new(e.x, e.y),
                r_m: geom::body_radius_m(geom::DEFAULT_HEIGHT_M),
                kind: FightPlaceKind::Exit,
                beyond: None,
                drop_m: None,
                line: None,
                line_side: None,
                surface: None,
            };
            (ZoneId(e.id.0), place)
        })
        .collect()
}

/// Opens a fight over the scene's cast (the arena -> fight sync of w2 3.11): every living actor on
/// the arena with a side becomes a combatant with its sheet, position and facing; beasts carry their
/// natural weapons; the env takes the scene's light and footing. Replaces any fight already there.
///
/// Two parts of the env stay empty on purpose (DECISIONS 38). `body`: the world body owns heat and cold
/// and steps in the scene's own environment (w3 3.15). `blow_db` / `ambient_db`: in a scene hearing alone
/// does not make a fighter aware of a strike (s10 5.5 step 4), so the blow gives no sound signal.
pub fn open_fight(s: &mut Scene) -> bool {
    let mut st = FightState {
        arena: FightArena {
            pos: BTreeMap::new(),
            facing: BTreeMap::new(),
            places: exit_places(s),
            place: Some(s.place),
            body_r_m: Some(geom::body_radius_m(geom::DEFAULT_HEIGHT_M)),
        },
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
            lux: s.lux().unwrap_or(0.0),
            footing: s.env.as_ref().map_or(Footing::Good, |e| e.ground.footing),
            situation: None,
            body: fight_body_env(s),
            blow_db: None,
            ambient_db: None,
            gravity: s.gravity,
        },
        status: BTreeMap::new(),
        forced: BTreeMap::new(),
        turns: BTreeMap::new(),
        rear: BTreeMap::new(),
        carried: vec![],
        moment: s.moment,
        aid_work: BTreeMap::new(),
        time_s: s.seconds,
    };
    note_no_env(s);
    for a in s.actors.values_mut().filter(|a| a.side.is_some()) {
        lay_down(a);
    }
    for a in s.actors.values().filter(|a| a.alive && a.pos.is_some()) {
        seat(&mut st, a, s.minute);
    }
    let live = st.active_sides().len() >= 2;
    s.fight = Some(st);
    sync_gear(s);
    // a new fight forms up anew (w2 3.7)
    s.space.form = crate::formations::FormState::default();
    // who is down already is no news to his side
    s.morale.down = down_now(s);
    s.morale.fell_late.clear();
    s.morale.nerve.clear();
    s.morale.quiet = false;
    live
}

/// Weapon keys of a beast for the fight: catalogue weapons as they are, a natural part (teeth,
/// claws, ...) as its mass-scaled row `<key>.<actor>` (registered by `ScenePorts::of`).
pub fn natural_keys(a: &crate::scene::SceneActor) -> Vec<WeaponKey> {
    let cat = we_checks::combat::Catalog::standard();
    let Some(b) = &a.beast else { return vec![] };
    b.weapons
        .iter()
        .map(|k| {
            if cat.weapon(k.as_str()).is_ok() {
                k.clone()
            } else {
                crate::creatures::natural_weapon_of(k.as_str(), a.sheet.mass_kg, a.id)
                    .and_then(|w| WeaponKey::new(w.name).ok())
                    .unwrap_or_else(|| k.clone())
            }
        })
        .collect()
}

/// Hide rows of a beast worn in the fight (w2 3.11 link_beast: hide armour into gear.worn).
pub fn hide_keys(a: &crate::scene::SceneActor) -> Vec<WeaponKey> {
    let Some(b) = &a.beast else { return vec![] };
    if !b.hide.iter().any(|h| h.as_str() == "hide") {
        return b.hide.clone();
    }
    match crate::creatures::hide_layer_of(a.sheet.mass_kg, a.id) {
        Some(l) => WeaponKey::new(l.name).ok().into_iter().collect(),
        None => vec![],
    }
}

/// \[NEW\] The fight row a thing in the hand strikes and parries with: the weapon's own, else that of a tool
/// (`we_sim::gear::TOOL_STRIKES`). `SceneItem.weapon` stays that of things made for the fight, so a man with a hoe is
/// no armed man to look at. None = broken, or nothing to strike with.
pub fn strike_key(it: &crate::scene::SceneItem) -> Option<WeaponKey> {
    if it.state == ItemState::Broken {
        return None;
    }
    match (&it.weapon, it.kind) {
        (Some(w), _) => Some(w.clone()),
        (None, ItemKind::Weapon) => WeaponKey::new(we_checks::combat::weapon_row(&it.spec)).ok(),
        _ => WeaponKey::new(we_sim::gear::tool_strike(&it.spec)?.key).ok(),
    }
}

/// \[NEW\] What a bow shoots, and the sheaf of it a man carries (`we_mind::person::trades`).
pub(super) const ARROW: &str = "longbow_arrow";
pub(super) const SHEAF: &str = "arrows";

/// \[NEW\] `strike_key` in the hands of who has the thing: a bow without arrows on him strikes nobody.
pub(super) fn ready_key(s: &Scene, it: &crate::scene::SceneItem) -> Option<WeaponKey> {
    let key = strike_key(it)?;
    let sheaf = |x: &crate::scene::SceneItem| {
        x.spec == SHEAF && x.holder.is_some() && x.holder == it.holder
    };
    (key.as_str() != ARROW || s.items.values().any(sheaf)).then_some(key)
}

/// \[NEW\] Brings the fight's gear and items in step with the scene: what each fighter holds in the
/// hands (weapon key = the item's own, else the fight row of its spec; a weapon the catalogue does not
/// know is a gap and fights as a thing, and so does a broken one), the armour he wears (a layer nobody
/// knows is a gap and protects nobody), what is carried, and what lies on the ground. Run when a fight opens and before every fight moment, so that draw/stow/drop of the hand
/// link are seen by the resolver.
pub fn sync_gear(s: &mut Scene) {
    let Some(mut f) = s.fight.take() else { return };
    let catalog = we_sim::gear::fight_catalog();
    let (mut unknown, mut unknown_armor): (Vec<ItemId>, Vec<ItemId>) = (Vec::new(), Vec::new());
    f.items.clear();
    for it in s.items.values() {
        let mine = it.holder.is_some_and(|h| f.sides.contains_key(&h));
        if !mine && it.at.is_none() {
            continue;
        }
        let broken = it.state == ItemState::Broken;
        let row = ready_key(s, it);
        let weapon = row.clone().filter(|k| catalog.weapon(k.as_str()).is_ok());
        if row.is_some() && weapon.is_none() {
            unknown.push(it.id);
        }
        let kind = match (it.kind, it.spec.as_str()) {
            (ItemKind::Weapon, _) if weapon.is_some() => FightItemKind::Weapon,
            (ItemKind::Shield, _) if !broken => FightItemKind::Shield,
            // a used one went back to the world broken (`ItemsLink::scene_end`): it dresses nothing more
            (_, "bandage" | "rag" | "cloth") if !broken => FightItemKind::Bandage,
            (_, "tourniquet") if !broken => FightItemKind::Tourniquet,
            _ => FightItemKind::Thing,
        };
        f.items.insert(
            it.id,
            FightItem {
                kind,
                weapon,
                mass_kg: it.mass_kg.max(0.0),
                width_m: None,
                pos: if mine { None } else { it.at },
                wet_mass_kg: None,
                consumed: true,
                sharp: it.sharp,
                edge: it.edge,
            },
        );
    }
    for a in s.actors.values().filter(|a| f.sides.contains_key(&a.id)) {
        let hands: Vec<Option<ItemId>> = a
            .hands
            .iter()
            .map(|h| h.filter(|i| f.items.contains_key(i)))
            .collect();
        let carried: Vec<ItemId> = s
            .items
            .values()
            .filter(|i| i.holder == Some(a.id) && !a.holds(i.id) && !i.worn)
            .map(|i| i.id)
            .collect();
        // two layers of one kind are two things, and both count
        let mut worn = hide_keys(a);
        for it in s.items.values().filter(|i| {
            i.holder == Some(a.id)
                && i.worn
                && i.kind == ItemKind::Armor
                && i.state != ItemState::Broken
        }) {
            let layer = catalog
                .armor_layer(we_sim::gear::alias(&it.spec))
                .ok()
                .and_then(|l| WeaponKey::new(l.name.clone()).ok());
            match layer {
                Some(k) => worn.push(k),
                None => unknown_armor.push(it.id),
            }
        }
        f.gear.insert(
            a.id,
            Gear {
                hands,
                worn,
                carried,
            },
        );
    }
    s.fight = Some(f);
    for i in unknown {
        s.gap(LinkId::Fight, "fight.unknown_weapon", i);
    }
    for i in unknown_armor {
        s.gap(LinkId::Fight, "fight.unknown_armor", i);
    }
}

/// \[NEW\] The other way after a fight moment: hands and ground items of the scene follow the fight
/// (a weapon knocked out or wrested, an item dropped).
pub(super) fn mirror_gear(s: &mut Scene, st: &FightState) {
    for (a, g) in &st.gear {
        let Some(x) = s.actors.get_mut(a) else {
            continue;
        };
        if x.hands.len() == g.hands.len() {
            x.hands = g.hands.clone();
        }
        for i in g.hands.iter().flatten() {
            if let Some(it) = s.items.get_mut(i) {
                it.holder = Some(*a);
                it.slot = Some(PersonSlot::Hand);
                it.at = None;
            }
        }
    }
    for (i, fi) in &st.items {
        if let (Some(p), Some(it)) = (fi.pos, s.items.get_mut(i)) {
            it.holder = None;
            it.slot = None;
            it.at = Some(p);
        }
    }
}

/// Hunger and diet of a scene actor at scene minute `minute` (s10 2.8 FighterInfo.hungry / eats): a
/// beast is hungry while alive, a carnivore and past its digestion; it preys on the species of its diet,
/// a man-eater on persons too. A person has neither.
pub fn beast_drive(a: &crate::scene::SceneActor, minute: i64) -> (bool, BTreeSet<DietItem>) {
    let Some(b) = &a.beast else {
        return (false, BTreeSet::new());
    };
    let mut eats: BTreeSet<DietItem> = b.prey.iter().copied().map(DietItem::Species).collect();
    if b.eats_humans {
        eats.insert(DietItem::Sapient);
    }
    (a.alive && b.carnivore && b.full_min <= minute, eats)
}

/// Out cold or dead by the sheet or the fight: a faint or unconscious condition, a blood loss nobody is
/// awake with, or a Fainted, Dead or Drowned status. A fighter without a world body (a beast) faints only
/// here: `SceneActor.unconscious` follows the world body and never tells of it.
pub fn senseless(s: &Scene, a: ActorId) -> bool {
    let by_sheet = s.actor(a).is_some_and(|x| {
        let out = [cond::FAINTED, cond::UNCONSCIOUS]
            .iter()
            .any(|c| we_fight::predicates::has_cond(&x.sheet, c));
        out || we_fight::kernel::actor_of(&x.sheet).is_ok_and(|b| !we_checks::actor::can_act(&b))
    });
    by_sheet
        || s.fight.as_ref().is_some_and(|f| {
            [
                FightStatus::Fainted,
                FightStatus::Dead,
                FightStatus::Drowned,
            ]
            .iter()
            .any(|st| f.has_status(a, *st))
        })
}
