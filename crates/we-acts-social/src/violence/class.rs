use super::*;

/// Breath left to a choked victim by check degree.
pub fn vent_by_degree(d: i8) -> f64 {
    match d {
        3 => 0.0,
        2 => 0.05,
        1 => 0.2,
        -1 => 0.7,
        _ => 1.0,
    }
}

/// Tool multipliers for breaking (lever 2.0, heavy 2.5, edge 1.5).
pub fn tool_mult(p: ThingProp) -> f64 {
    match p {
        ThingProp::Lever => 2.0,
        ThingProp::Heavy => 2.5,
        ThingProp::Edge => 1.5,
        _ => 1.0,
    }
}

impl WeaponClass {
    /// Damage kind of the weapon.
    pub fn wound_kind(self) -> WoundKind {
        match self {
            WeaponClass::Knife | WeaponClass::Sword => WoundKind::Cut,
            WeaponClass::Spear => WoundKind::Pierce,
            WeaponClass::Club | WeaponClass::Fist => WoundKind::Blunt,
        }
    }

    /// Execute aims: cut -> neck, pierce -> chest, blunt -> head.
    pub fn execute_aim(self) -> BodyPart {
        match self.wound_kind() {
            WoundKind::Cut => BodyPart::Neck,
            WoundKind::Pierce => BodyPart::Chest,
            _ => BodyPart::Head,
        }
    }
}

pub(in super::super) const fn dr(
    when: DelegateCond,
    path: DelegatePath,
    verb: &'static str,
    target_kind: TargetKind,
) -> DelegateRule {
    DelegateRule {
        when,
        path,
        verb,
        target_kind,
    }
}

pub(in super::super) const fn ps(prim: Prim, at: At, roles: &'static [Role]) -> PlanStep {
    PlanStep { prim, at, roles }
}

pub(in super::super) const fn ck(
    kind: CheckKind,
    skill: Option<SkillId>,
    difficulty: Difficulty,
    versus: Option<SkillId>,
    resist: Option<Difficulty>,
) -> CheckCfg {
    CheckCfg {
        kind,
        skill,
        difficulty,
        versus,
        resist_difficulty: resist,
        bonds_skill: None,
        bonds_difficulty: None,
    }
}

pub(in super::super) const fn tr(kind: VTrace, on: TraceOn, when: TraceWhen) -> TraceRule {
    TraceRule { kind, on, when }
}

pub(in super::super) const fn sg(
    sight: SightKind,
    sound: Option<Volume>,
    victim: Option<Volume>,
    threat: bool,
) -> ClassSig {
    ClassSig {
        sight,
        sound,
        victim,
        threat,
    }
}

pub(in super::super) fn base(cls: VCls) -> VClass {
    VClass {
        cls,
        need_patient: true,
        needs: &[],
        delegate: &[],
        native: false,
        plan: &[],
        check: ck(K::None, None, D::Average, None, None),
        work: (WorkUnit::Round, 1.0),
        met: Met::Rest,
        met_resisted: None,
        process: false,
        take: None,
        sig: sg(SightKind::Figure, None, None, false),
        trace: &[],
        offence: None,
        offence_wound: None,
        skip_captive: false,
        skip_war: false,
        skip_sentence: false,
        skip_own: false,
        offer: OfferKind::Never,
    }
}

/// The class table (classes.json, embedded as Rust data).
pub fn class(cls: VCls) -> VClass {
    use VCls as C;
    let mut c = base(cls);
    match cls {
        C::Attack => {
            c.delegate = const {
                &[
                    dr(W::Fight, P::Fight, "strike", T::Enemy),
                    dr(W::Always, P::World, "strike", T::Person),
                ]
            };
            c.plan = const {
                &[
                    ps(Prim::MoveSelf, At::Before, PAT),
                    ps(Prim::Strike, At::During, PAT),
                ]
            };
            c.met = Met::Fight;
            c.offence = Some(Offence::Struck);
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Strike => {
            c.delegate = const {
                &[
                    dr(W::Fight, P::Fight, "strike", T::Enemy),
                    dr(W::Always, P::World, "strike", T::Person),
                ]
            };
            c.plan = const { &[ps(Prim::Strike, At::During, PAT)] };
            c.met = Met::Fight;
            c.offence = Some(Offence::Struck);
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Grab => {
            c.delegate = const {
                &[
                    dr(W::Fight, P::Fight, "grab", T::Enemy),
                    dr(W::Always, P::World, "grab", T::Person),
                ]
            };
            c.plan = const { &[ps(Prim::Grasp, At::During, PAT)] };
            c.met = Met::Wrestle;
            c.offence = Some(Offence::Struck);
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), None, true);
        }
        C::Shove => {
            c.delegate = const {
                &[
                    dr(W::Fight, P::Fight, "shove", T::Enemy),
                    dr(W::Always, P::World, "push", T::Person),
                ]
            };
            c.plan = const { &[ps(Prim::ExertForce, At::During, PAT)] };
            c.met = Met::Wrestle;
            c.offence = Some(Offence::Struck);
        }
        C::Restrain => {
            c.delegate = const {
                &[
                    dr(W::Fight, P::Fight, "keep", T::Enemy),
                    dr(W::Always, P::World, "hold", T::Person),
                ]
            };
            c.plan = const { &[ps(Prim::Grasp, At::During, PAT)] };
            c.met = Met::Wrestle;
            c.offence = Some(Offence::Struck);
        }
        C::Wrestle => {
            c.delegate = const { &[dr(W::Always, P::World, "wrestle", T::Person)] };
            c.plan = const { &[ps(Prim::BodyContact, At::During, PAT)] };
            c.met = Met::Wrestle;
        }
        C::DragOff => {
            c.delegate = const {
                &[
                    dr(W::Fight, P::Fight, "drag", T::Enemy),
                    dr(W::Always, P::World, "drag_out", T::Person),
                ]
            };
            c.plan = const {
                &[
                    ps(Prim::Grasp, At::Before, PAT),
                    ps(Prim::Carry, At::During, PAT),
                ]
            };
            c.met = Met::Drag;
            c.offence = Some(Offence::Abducted);
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), None, false);
        }
        C::Surrender => {
            c.need_patient = false;
            c.delegate = const {
                &[
                    dr(W::Fight, P::Fight, "surrender", T::None),
                    dr(W::Always, P::World, "surrender", T::None),
                ]
            };
            c.plan = const { &[ps(Prim::Gesture, At::During, NONE)] };
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, false);
        }
        C::Flee => {
            c.need_patient = false;
            c.delegate = const {
                &[
                    dr(W::Fight, P::Fight, "flee", T::None),
                    dr(W::Always, P::World, "run", T::Place),
                ]
            };
            c.plan = const { &[ps(Prim::MoveSelf, At::During, NONE)] };
            c.met = Met::Run14_5;
            c.sig = sg(SightKind::Motion, Some(Volume::Normal), None, false);
        }
        C::Pursue => {
            c.delegate = const { &[dr(W::Always, P::Link, "pursue", T::Person)] };
            c.plan = const { &[ps(Prim::MoveSelf, At::During, PAT)] };
            c.met = Met::Run14_5;
            c.sig = sg(SightKind::Motion, Some(Volume::Normal), None, true);
        }
        C::Breakthrough => {
            c.need_patient = false;
            c.delegate = const { &[dr(W::Fight, P::Fight, "breach", T::Place)] };
            c.plan = const { &[ps(Prim::MoveSelf, At::During, NONE)] };
            c.met = Met::Run14_5;
            c.sig = sg(SightKind::Motion, Some(Volume::Loud), None, false);
        }
        C::Threaten => {
            c.delegate = const { &[dr(W::Always, P::Link, "intimidate", T::Person)] };
            c.plan = const { &[ps(Prim::Gesture, At::During, PAT)] };
            c.offence = Some(Offence::Insulted);
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Defend => {
            c.need_patient = false;
            c.delegate = const { &[dr(W::Fight, P::Fight, "hold", T::None)] };
            c.plan = const { &[ps(Prim::Posture, At::During, NONE)] };
            c.met = Met::FightLight;
        }
        C::Hide => {
            c.need_patient = false;
            c.delegate = const { &[dr(W::Always, P::World, "hide", T::Place)] };
            c.plan = const { &[ps(Prim::Posture, At::During, NONE)] };
            c.sig = sg(SightKind::Motion, None, None, false);
        }
        C::BreakDoor => {
            c.delegate = const { &[dr(W::Always, P::World, "kick_door", T::Door)] };
            c.plan = const { &[ps(Prim::Strike, At::During, PAT)] };
            c.met = Met::Fight;
            c.offence = Some(Offence::Trespass);
            c.sig = sg(SightKind::Figure, Some(Volume::Shout), None, false);
        }
        C::Beat => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient];
            c.delegate = const { &[dr(W::FightResisting, P::Fight, "strike", T::Enemy)] };
            c.plan = const {
                &[
                    ps(Prim::MoveSelf, At::Before, PAT),
                    ps(Prim::Strike, At::During, PAT),
                ]
            };
            c.check = ck(K::Blow, None, D::Average, None, None);
            c.met = Met::Fight;
            c.process = true;
            c.trace = const {
                &[
                    tr(Tr::Blood, On::Place, Wh::Bleeding),
                    tr(Tr::Scuffle, On::Place, Wh::Always),
                    tr(Tr::Bruises, On::Patient, Wh::Wound),
                ]
            };
            c.offence = Some(Offence::Struck);
            c.offence_wound = Some(Offence::Wounded);
            c.offer = OfferKind::Helpless;
            c.sig = sg(
                SightKind::Figure,
                Some(Volume::Loud),
                Some(Volume::Shout),
                true,
            );
        }
        C::Choke => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient, N::Hands, N::JawsOk];
            c.plan = const {
                &[
                    ps(Prim::Grasp, At::Before, PAT),
                    ps(Prim::ExertForce, At::During, PAT),
                    ps(Prim::KeepDoing, At::During, NONE),
                ]
            };
            c.check = ck(K::Grip, WR, D::Easy, WR, Some(D::Hard));
            c.met = Met::Wrestle;
            c.process = true;
            c.trace = const {
                &[
                    tr(Tr::NeckMarks, On::Patient, Wh::Success),
                    tr(Tr::Scuffle, On::Place, Wh::Resisted),
                ]
            };
            c.offence = Some(Offence::Wounded);
            c.offer = OfferKind::Held;
            c.sig = sg(SightKind::Figure, Some(Volume::Undertone), None, true);
        }
        C::Bind => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands2];
            c.delegate = const { &[dr(W::CaptiveHeld, P::Link, "bind_prisoner", T::Person)] };
            c.plan = const {
                &[
                    ps(Prim::Grasp, At::Before, PAT),
                    ps(
                        Prim::Attach,
                        At::During,
                        &[Role::Patient, Role::Instrument, Role::Destination],
                    ),
                    ps(
                        Prim::TransferPossession,
                        At::After,
                        &[Role::Instrument, Role::Patient],
                    ),
                ]
            };
            c.check = ck(
                K::Craft,
                Some(SkillId::CRAFT),
                D::Easy,
                WR,
                Some(D::VeryHard),
            );
            c.work = (WorkUnit::Manual, BIND_WRISTS_N);
            c.met = Met::Cooking;
            c.met_resisted = Some(Met::Wrestle);
            c.process = true;
            c.trace = const {
                &[
                    tr(Tr::RopeMarks, On::Patient, Wh::Success),
                    tr(Tr::Scuffle, On::Place, Wh::Resisted),
                ]
            };
            c.offence = Some(Offence::Confined);
            c.offer = OfferKind::Helpless;
            c.sig = sg(
                SightKind::Figure,
                Some(Volume::Whisper),
                Some(Volume::Shout),
                false,
            );
        }
        C::Gag | C::Blindfold => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands];
            c.plan = const {
                &[
                    ps(Prim::Grasp, At::Before, PAT),
                    ps(Prim::Attach, At::During, &[Role::Instrument, Role::Patient]),
                ]
            };
            let d = if cls == C::Gag { D::Easy } else { D::Routine };
            c.check = ck(K::Craft, Some(SkillId::CRAFT), d, WR, Some(D::Hard));
            c.work = (
                WorkUnit::Manual,
                if cls == C::Gag { GAG_N } else { BLINDFOLD_N },
            );
            c.met = Met::Cooking;
            c.met_resisted = Some(Met::Wrestle);
            c.offence = Some(Offence::Confined);
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Whisper), None, false);
        }
        C::Disarm => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands];
            c.delegate = const {
                &[
                    dr(W::CaptiveHeld, P::Link, "disarm_prisoner", T::Person),
                    dr(W::FightResisting, P::Fight, "wrest", T::Item),
                ]
            };
            c.plan = const {
                &[
                    ps(Prim::Grasp, At::During, &[Role::Instrument]),
                    ps(Prim::TransferPossession, At::After, &[Role::Instrument]),
                ]
            };
            c.check = ck(K::Grip, WR, D::Routine, WR, Some(D::Hard));
            c.work = (WorkUnit::Manual, TAKE_N);
            c.met = Met::Wrestle;
            c.take = Some(TakeKind::Weapons);
            c.trace = const { &[tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Robbed);
            c.skip_captive = true;
            c.offer = OfferKind::Armed;
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), None, true);
        }
        C::Rob => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands];
            c.delegate = const { &[dr(W::FightResisting, P::Fight, "wrest", T::Item)] };
            c.plan = const {
                &[
                    ps(Prim::Search, At::Before, PAT),
                    ps(Prim::Grasp, At::During, &[Role::Material]),
                    ps(Prim::TransferPossession, At::After, &[Role::Material]),
                ]
            };
            c.check = ck(K::Grip, WR, D::Routine, WR, Some(D::Hard));
            c.work = (WorkUnit::Manual, ROB_N);
            c.met = Met::Wrestle;
            c.take = Some(TakeKind::Things);
            c.trace = const { &[tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Robbed);
            c.offer = OfferKind::Helpless;
            c.sig = sg(
                SightKind::Figure,
                Some(Volume::Normal),
                Some(Volume::Shout),
                true,
            );
        }
        C::Capture => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient];
            c.delegate = const {
                &[
                    dr(W::CaptiveAsked, P::Link, "take_prisoner", T::Person),
                    dr(W::FightResisting, P::Fight, "grab", T::Enemy),
                ]
            };
            c.plan = const {
                &[
                    ps(Prim::Grasp, At::During, PAT),
                    ps(Prim::Command, At::After, PAT),
                ]
            };
            c.check = ck(K::Grip, WR, D::Routine, WR, Some(D::VeryHard));
            c.work = (WorkUnit::Manual, CAPTURE_N);
            c.met = Met::Wrestle;
            c.trace = const { &[tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Abducted);
            c.skip_war = true;
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Guard => {
            c.native = true;
            c.delegate = const { &[dr(W::CaptiveHeld, P::Link, "guard_prisoner", T::Person)] };
            c.plan = const {
                &[
                    ps(Prim::Perceive, At::During, PAT),
                    ps(Prim::KeepDoing, At::During, NONE),
                ]
            };
            c.process = true;
            c.offer = OfferKind::Always;
        }
        C::Torture => {
            c.native = true;
            c.needs = &[N::Contact, N::Hands, N::AlivePatient, N::PatientFeels];
            c.plan = const {
                &[
                    ps(Prim::Strike, At::During, PAT),
                    ps(Prim::KeepDoing, At::During, NONE),
                ]
            };
            c.check = ck(K::Blow, None, D::Average, None, None);
            c.met = Met::FightLight;
            c.process = true;
            c.trace = const {
                &[
                    tr(Tr::Blood, On::Place, Wh::Bleeding),
                    tr(Tr::Bruises, On::Patient, Wh::Wound),
                ]
            };
            c.offence = Some(Offence::Tortured);
            c.offer = OfferKind::HelplessResistFree;
            c.sig = sg(
                SightKind::Figure,
                Some(Volume::Normal),
                Some(Volume::Shout),
                true,
            );
        }
        C::Execute => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient];
            c.delegate = const {
                &[
                    dr(W::FightResisting, P::Fight, "strike", T::Enemy),
                    dr(W::Resisting, P::World, "strike", T::Person),
                ]
            };
            c.plan = const {
                &[
                    ps(Prim::Grasp, At::Before, &[Role::Instrument]),
                    ps(Prim::Strike, At::During, &[Role::Patient, Role::Instrument]),
                ]
            };
            c.check = ck(K::Blow, None, D::Average, None, None);
            c.met = Met::Fight;
            c.process = true;
            c.trace = const { &[tr(Tr::Blood, On::Place, Wh::Bleeding)] };
            c.offence = Some(Offence::Killed);
            c.skip_sentence = true;
            c.offer = OfferKind::Helpless;
            c.sig = sg(
                SightKind::Figure,
                Some(Volume::Loud),
                Some(Volume::Shout),
                true,
            );
        }
        C::Stun => {
            c.native = true;
            c.needs = &[N::Contact, N::AlivePatient];
            c.delegate = const {
                &[
                    dr(W::FightResisting, P::Fight, "strike", T::Enemy),
                    dr(W::Resisting, P::World, "strike", T::Person),
                ]
            };
            c.plan = const {
                &[ps(
                    Prim::Strike,
                    At::During,
                    &[Role::Patient, Role::Instrument],
                )]
            };
            c.check = ck(K::Blow, None, D::Average, None, None);
            c.met = Met::Fight;
            c.trace = const { &[tr(Tr::Blood, On::Place, Wh::Bleeding)] };
            c.offence = Some(Offence::Struck);
            c.offence_wound = Some(Offence::Wounded);
            c.offer = OfferKind::Helpless;
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, true);
        }
        C::Poison => {
            c.native = true;
            c.need_patient = false;
            c.needs = &[N::Hands, N::NotWater];
            c.plan = const {
                &[
                    ps(Prim::Grasp, At::Before, &[Role::Instrument]),
                    ps(Prim::Mix, At::During, &[Role::Instrument, Role::Material]),
                    ps(Prim::Release, At::After, &[Role::Instrument]),
                ]
            };
            c.check = ck(K::Sneak, Some(SkillId::STEALTH), D::Average, None, None);
            c.work = (WorkUnit::Manual, POISON_N);
            c.trace = const { &[tr(Tr::PoisonSmell, On::Material, Wh::Success)] };
            c.offence = Some(Offence::Wounded);
            c.offer = OfferKind::Toxic;
            c.sig = sg(SightKind::Detail, None, None, false);
        }
        C::Ambush => {
            c.native = true;
            c.plan = const {
                &[
                    ps(Prim::MoveSelf, At::Before, &[Role::Place]),
                    ps(Prim::Posture, At::Before, NONE),
                    ps(Prim::Wait, At::During, PAT),
                    ps(Prim::Perceive, At::During, PAT),
                    ps(Prim::Strike, At::After, &[Role::Patient, Role::Instrument]),
                ]
            };
            c.check = ck(K::Sneak, Some(SkillId::STEALTH), D::Average, None, None);
            c.process = true;
            c.trace = const { &[tr(Tr::Lair, On::Place, Wh::Always)] };
            c.offer = OfferKind::Always;
            c.sig = sg(SightKind::Motion, None, None, false);
        }
        C::LockIn => {
            c.native = true;
            c.needs = &[N::Hands];
            c.plan = const {
                &[
                    ps(Prim::ExertForce, At::Before, PAT),
                    ps(Prim::Close, At::During, &[Role::Destination]),
                    ps(
                        Prim::Operate,
                        At::After,
                        &[Role::Destination, Role::Instrument],
                    ),
                ]
            };
            c.check = ck(K::Push, WR, D::Routine, WR, Some(D::Hard));
            c.work = (WorkUnit::Door, 1.0);
            c.met = Met::Walk;
            c.met_resisted = Some(Met::Wrestle);
            c.trace = const { &[tr(Tr::Scuffle, On::Place, Wh::Resisted)] };
            c.offence = Some(Offence::Confined);
            c.skip_captive = true;
            c.offer = OfferKind::Door;
            c.sig = sg(SightKind::Figure, Some(Volume::Loud), None, false);
        }
        C::Shield => {
            c.native = true;
            c.delegate = const { &[dr(W::Fight, P::Fight, "cover", T::AllyUp)] };
            c.plan = const {
                &[
                    ps(Prim::MoveSelf, At::Before, PAT),
                    ps(Prim::Posture, At::During, NONE),
                ]
            };
            c.work = (WorkUnit::Step, 2.0);
            c.met = Met::Walk;
            c.process = true;
            c.offer = OfferKind::Always;
        }
        C::BreakBarrier => {
            c.native = true;
            c.needs = &[N::Contact];
            c.plan = const {
                &[
                    ps(Prim::Strike, At::During, &[Role::Patient, Role::Instrument]),
                    ps(Prim::Break, At::After, PAT),
                ]
            };
            c.check = ck(K::Force, None, D::Average, None, None);
            c.met = Met::Fight;
            c.process = true;
            c.trace = const { &[tr(Tr::Splinters, On::Place, Wh::Success)] };
            c.offence = Some(Offence::Trespass);
            c.skip_own = true;
            c.offer = OfferKind::Barrier;
            c.sig = sg(SightKind::Figure, Some(Volume::Shout), None, false);
        }
        C::BreakFree => {
            c.native = true;
            c.need_patient = false;
            c.plan = const {
                &[
                    ps(Prim::ExertForce, At::During, NONE),
                    ps(Prim::Detach, At::After, NONE),
                ]
            };
            c.check = CheckCfg {
                kind: K::Grip,
                skill: WR,
                difficulty: D::Average,
                versus: WR,
                resist_difficulty: None,
                bonds_skill: Some(SkillId::CRAFT),
                bonds_difficulty: Some(D::Hard),
            };
            c.met = Met::Wrestle;
            c.process = true;
            c.offer = OfferKind::Restrained;
            c.sig = sg(SightKind::Figure, Some(Volume::Normal), None, false);
        }
    }
    c
}

/// Load-time validation (s13 3.2): every class has native or delegate; closed sets hold by type.
pub fn validate() -> Result<(), String> {
    for c in VCls::ALL {
        let k = class(*c);
        if !k.native && k.delegate.is_empty() {
            return Err(format!("{}: no executor and no delegate", c.key()));
        }
        for d in k.delegate {
            if d.path == DelegatePath::Fight
                && fight_move(
                    ActorId::Person(we_core::id::PersonId(0)),
                    d.verb,
                    None,
                    d.target_kind,
                )
                .is_none()
            {
                return Err(format!("{}: unknown fight move {}", c.key(), d.verb));
            }
        }
        if k.native && k.plan.is_empty() {
            return Err(format!("{}: native class without plan", c.key()));
        }
    }
    Ok(())
}

impl Thing {
    pub fn new(id: Ent) -> Thing {
        Thing {
            id,
            props: BTreeSet::new(),
            weapon: None,
            owner: None,
            substance: None,
        }
    }

    #[must_use]
    pub fn with(mut self, p: ThingProp) -> Thing {
        self.props.insert(p);
        self
    }

    pub fn has(&self, p: ThingProp) -> bool {
        self.props.contains(&p)
    }
}

pub(in super::super) fn yes() -> bool {
    true
}

impl VActor {
    pub fn person(id: ActorId) -> VActor {
        VActor {
            id,
            beast: false,
            alive: true,
            conscious: true,
            asleep: false,
            hands_free: Some(2),
            hands: 2,
            jaws: false,
            spent: false,
            in_water: false,
            held: Vec::new(),
            owned: Vec::new(),
            reach_m: None,
            pace: 1.0,
            bound: false,
            bound_firm: true,
            held_by: Vec::new(),
            blind: false,
            keys: BTreeSet::new(),
        }
    }

    pub(in super::super) fn free(&self) -> u8 {
        self.hands_free.unwrap_or(self.hands)
    }
}
