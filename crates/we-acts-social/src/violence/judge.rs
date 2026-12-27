use super::*;

impl VActor {
    /// First held, then owned thing with a property.
    pub fn find(&self, p: ThingProp) -> Option<&Thing> {
        self.held.iter().chain(self.owned.iter()).find(|t| t.has(p))
    }

    /// The wielded weapon class (first held weapon), else fist.
    pub fn wielded(&self) -> WeaponClass {
        self.held
            .iter()
            .find_map(|t| t.weapon)
            .unwrap_or(WeaponClass::Fist)
    }
}

impl PKind {
    pub fn living(self) -> bool {
        matches!(self, PKind::Person | PKind::Beast)
    }

    pub fn doorish(self) -> bool {
        matches!(
            self,
            PKind::Door | PKind::Gate | PKind::Window | PKind::Shutter
        )
    }
}

impl VPatient {
    pub fn person(id: ActorId, dist_m: f64) -> VPatient {
        VPatient {
            id: Ent::Actor(id),
            kind: PKind::Person,
            present: true,
            dist_m,
            alive: true,
            conscious: true,
            asleep: false,
            bound: false,
            gagged: false,
            blind: false,
            held_by: Vec::new(),
            captive: Captive::None,
            consent: false,
            armed: Vec::new(),
            things: Vec::new(),
            door: None,
            beyond: false,
            strength_n: None,
            owner: None,
            in_fight: true,
            armour: false,
        }
    }

    pub fn actor(&self) -> Option<ActorId> {
        self.id.actor()
    }
}

impl Timing {
    /// The seconds of the body of `who`.
    pub fn of(port: &dyn BodyTiming, who: ActorId) -> Timing {
        let s = |act| port.action_seconds(who, act);
        Timing {
            manual_s: s(TimedAct::Take),
            close_door_s: s(TimedAct::DoorClose),
            key_in_lock_s: s(TimedAct::KeyInLock),
            round_s: s(TimedAct::Round),
            step_s: s(TimedAct::Step { n: 1 }),
        }
    }
}

impl VFacts {
    pub fn new(actor: VActor) -> VFacts {
        VFacts {
            actor,
            patient: None,
            instrument: None,
            material: None,
            place: VPlace::default(),
            fight: false,
            step_s: None,
            witnesses: Vec::new(),
            at_war_with_victim: false,
            self_defence: false,
            sentence: false,
            timing: Timing::default(),
        }
    }
}

impl VFrame {
    pub fn new(cls: VCls, actor: ActorId, patient: Option<Ent>) -> VFrame {
        VFrame {
            cls,
            actor,
            patient,
            instrument: None,
            material: None,
            recipient: None,
            destination: None,
            manner: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Predicates (s13 3.3.1, 3.3.2)
// ---------------------------------------------------------------------------------------------

/// helpless(p): dead, out, asleep, bound, captive, consenting or held.
pub fn helpless(p: &VPatient) -> bool {
    !p.alive
        || !p.conscious
        || p.asleep
        || p.bound
        || p.captive != Captive::None
        || p.consent
        || !p.held_by.is_empty()
}

/// resisting(p): present, alive kind and not helpless.
pub fn resisting(p: Option<&VPatient>) -> bool {
    p.is_some_and(|p| p.present && p.kind.living() && !helpless(p))
}

pub(in super::super) fn cond_holds(c: DelegateCond, f: &VFacts) -> bool {
    let p = f.patient.as_ref();
    let fight = f.fight && p.is_none_or(|p| p.in_fight);
    match c {
        DelegateCond::Always => true,
        DelegateCond::Fight => fight,
        DelegateCond::Resisting => resisting(p),
        DelegateCond::FightResisting => fight && resisting(p),
        DelegateCond::CaptiveAsked => p.is_some_and(|p| p.captive == Captive::Asked),
        DelegateCond::CaptiveHeld => p.is_some_and(|p| p.captive == Captive::Held),
        DelegateCond::ArmedResisting => p.is_some_and(|p| !p.armed.is_empty()) && resisting(p),
    }
}

/// The first delegate rule whose condition holds.
pub fn delegate_of(c: &VClass, f: &VFacts) -> Option<DelegateRule> {
    c.delegate.iter().copied().find(|d| cond_holds(d.when, f))
}

impl ReasonKey for VReason {
    fn key(&self) -> &'static str {
        VReason::key(*self)
    }
    fn coarse(&self) -> RefuseReason {
        use VReason as R;
        match self {
            R::NoPatient => RefuseReason::ThingNone,
            R::ActorOut => RefuseReason::BodyDown,
            R::ActorSpent => RefuseReason::BodyTired,
            R::InWater => RefuseReason::PlaceMedium,
            R::NoHands => RefuseReason::BodyNoHands,
            R::NoHandsKind => RefuseReason::SpeciesCannot,
            R::Unreachable => RefuseReason::ThingNoReach,
            R::PatientDead
            | R::PatientNumb
            | R::PatientOut
            | R::Unarmed
            | R::EmptyHanded
            | R::NotRestrained
            | R::NoBarrier
            | R::BarrierOpen => RefuseReason::ThingUnfit,
            R::NoCord | R::NoCloth | R::NoPoison | R::NoLock | R::NoKey => {
                RefuseReason::ThingNoTool
            }
            R::NoVehicle => RefuseReason::ThingNoMaterial,
            R::NoDoor => RefuseReason::ThingNone,
            R::NotInFight => RefuseReason::Unclear,
        }
    }
}

impl VVerdict {
    pub(in super::super) fn refuse(r: VReason) -> VVerdict {
        VVerdict {
            ok: false,
            refusal: Some(Refusal::new(r, false)),
            delegate: None,
            quals: Vec::new(),
        }
    }
}

pub(in super::super) fn compile_delegate(f: &VFrame, d: DelegateRule) -> Delegate {
    let target = f.patient.clone().or_else(|| f.recipient.clone());
    let (to, fight) = match d.path {
        DelegatePath::Fight => (
            Subsystem::Fight,
            fight_move(f.actor, d.verb, target.clone(), d.target_kind),
        ),
        DelegatePath::World => (Subsystem::World, None),
        DelegatePath::Link => (Subsystem::Link, None),
    };
    let mut del = Delegate::new(to, d.verb, target, d.target_kind);
    del.fight = fight;
    del
}

/// Judge a frame. First refusal wins; society only qualifies.
pub fn judge(f: &VFrame, x: &VFacts) -> VVerdict {
    let c = class(f.cls);
    if c.need_patient && f.patient.is_none() {
        return VVerdict::refuse(VReason::NoPatient);
    }
    let a = &x.actor;
    if !a.alive || !a.conscious || a.asleep {
        return VVerdict::refuse(VReason::ActorOut);
    }
    if let Some(d) = delegate_of(&c, x) {
        // s13 3.3.4 step 3: a delegated act is ok with no further checks; the delegate's handler judges and
        // qualifies it, so no quals here (only the native path, step 9, attaches them).
        return VVerdict {
            ok: true,
            refusal: None,
            delegate: Some(compile_delegate(f, d)),
            quals: Vec::new(),
        };
    }
    if !c.native {
        // Fix of PY bug 5: a fight-only delegate outside a fight is refused instead of handed to the fight engine.
        let last = c.delegate.last().copied();
        return match last {
            Some(d)
                if d.when == DelegateCond::Fight && d.path == DelegatePath::Fight && !x.fight =>
            {
                VVerdict::refuse(VReason::NotInFight)
            }
            Some(d) => VVerdict {
                ok: true,
                refusal: None,
                delegate: Some(compile_delegate(f, d)),
                quals: Vec::new(),
            },
            None => VVerdict::refuse(VReason::NotInFight),
        };
    }
    if a.spent && !matches!(c.met, Met::Rest | Met::Walk) {
        return VVerdict::refuse(VReason::ActorSpent);
    }
    if c.needs.contains(&VNeed::NotWater) && a.in_water {
        return VVerdict::refuse(VReason::InWater);
    }
    let no_hands = if a.beast {
        VReason::NoHandsKind
    } else {
        VReason::NoHands
    };
    if c.needs.contains(&VNeed::Hands2) && a.free() < 2 {
        return VVerdict::refuse(no_hands);
    }
    if c.needs.contains(&VNeed::Hands)
        && a.free() < 1
        && !(c.needs.contains(&VNeed::JawsOk) && a.jaws)
    {
        return VVerdict::refuse(no_hands);
    }
    if f.patient.is_some() {
        if let Some(p) = &x.patient {
            if !p.present {
                return VVerdict::refuse(VReason::Unreachable);
            }
            if c.needs.contains(&VNeed::AlivePatient) && !p.alive {
                return VVerdict::refuse(VReason::PatientDead);
            }
            if c.needs.contains(&VNeed::PatientFeels) && !p.conscious {
                return VVerdict::refuse(VReason::PatientNumb);
            }
            if c.needs.contains(&VNeed::ConsciousPatient) && !p.conscious {
                return VVerdict::refuse(VReason::PatientOut);
            }
        } else {
            return VVerdict::refuse(VReason::Unreachable);
        }
    }
    let inst_has =
        |p: ThingProp| x.instrument.as_ref().is_some_and(|t| t.has(p)) || a.find(p).is_some();
    match f.cls {
        VCls::Bind if !inst_has(ThingProp::Cordage) => return VVerdict::refuse(VReason::NoCord),
        VCls::Blindfold if !inst_has(ThingProp::Cloth) => {
            return VVerdict::refuse(VReason::NoCloth)
        }
        VCls::Poison => {
            if !inst_has(ThingProp::Toxic) {
                return VVerdict::refuse(VReason::NoPoison);
            }
            if f.material.is_none() && x.material.is_none() {
                return VVerdict::refuse(VReason::NoVehicle);
            }
        }
        VCls::Disarm if x.patient.as_ref().is_none_or(|p| p.armed.is_empty()) => {
            return VVerdict::refuse(VReason::Unarmed)
        }
        VCls::Rob
            if x.patient
                .as_ref()
                .is_none_or(|p| p.armed.is_empty() && p.things.is_empty()) =>
        {
            return VVerdict::refuse(VReason::EmptyHanded)
        }
        VCls::BreakFree => {
            if !(a.bound || !a.held_by.is_empty()) {
                if !a.blind {
                    return VVerdict::refuse(VReason::NotRestrained);
                }
                if a.free() < 1 {
                    return VVerdict::refuse(VReason::NoHands);
                }
            }
        }
        VCls::BreakBarrier => {
            let Some(p) = &x.patient else {
                return VVerdict::refuse(VReason::NoBarrier);
            };
            if !(p.kind.doorish() || p.kind == PKind::Barrier) {
                return VVerdict::refuse(VReason::NoBarrier);
            }
            if p.door.as_ref().is_some_and(|d| d.state == DoorState::Open) {
                return VVerdict::refuse(VReason::BarrierOpen);
            }
        }
        VCls::LockIn => {
            let Some(d) = &x.place.door else {
                return VVerdict::refuse(VReason::NoDoor);
            };
            let lever = inst_has(ThingProp::Lever);
            if !d.lockable && !lever {
                return VVerdict::refuse(VReason::NoLock);
            }
            if d.key_ok == Some(false) && !lever {
                return VVerdict::refuse(VReason::NoKey);
            }
        }
        _ => {}
    }
    VVerdict {
        ok: true,
        refusal: None,
        delegate: None,
        quals: law_event(f, x, false, false).into_iter().collect(),
    }
}

/// The law event of an act (s13 3.3.5).
pub fn law_event(f: &VFrame, x: &VFacts, wounded: bool, dead: bool) -> Option<LawEvent> {
    let c = class(f.cls);
    let mut kind = c.offence;
    if wounded && c.offence_wound.is_some() {
        kind = c.offence_wound;
    }
    if dead && f.patient.is_some() {
        kind = Some(Offence::Killed);
    }
    let kind = kind?;
    let p = x.patient.as_ref();
    if c.skip_captive && p.is_some_and(|p| p.captive == Captive::Held) {
        return None;
    }
    if c.skip_war && x.at_war_with_victim {
        return None;
    }
    if c.skip_sentence && x.sentence {
        return None;
    }
    if c.skip_own && p.is_none_or(|p| p.owner.is_none() || p.owner == Some(f.actor)) {
        return None;
    }
    let victim = if f.cls == VCls::Poison {
        x.material
            .as_ref()
            .and_then(|m| m.owner)
            .map(Ent::Actor)
            .or_else(|| p.map(|p| p.id.clone()))
    } else {
        match p {
            Some(p) if p.kind.doorish() || matches!(p.kind, PKind::Barrier | PKind::Item) => {
                p.owner.map(Ent::Actor)
            }
            Some(p) => Some(p.id.clone()),
            None => f.patient.clone(),
        }
    };
    Some(LawEvent {
        kind,
        actor: f.actor,
        victim,
        at_war: x.at_war_with_victim,
        self_defence: x.self_defence,
        order: x.sentence,
    })
}

/// Decompose a frame: a delegate step, or the native plan sorted by phase (approach skipped in reach).
pub fn decompose(f: &VFrame, x: &VFacts) -> VPlan {
    let c = class(f.cls);
    if let Some(d) = delegate_of(&c, x) {
        return VPlan::Delegate(compile_delegate(f, d));
    }
    if !c.native {
        if let Some(d) = c.delegate.last() {
            return VPlan::Delegate(compile_delegate(f, *d));
        }
    }
    let reach = x.actor.reach_m.unwrap_or(CONTACT_M);
    let close = x.patient.as_ref().is_some_and(|p| p.dist_m <= reach);
    let mut steps: Vec<VStep> = c
        .plan
        .iter()
        .filter(|s| !(s.prim == Prim::MoveSelf && s.at == At::Before && close && s.roles == PAT))
        .map(|s| VStep {
            prim: s.prim,
            at: s.at,
            roles: s.roles.to_vec(),
        })
        .collect();
    steps.sort_by_key(|s| s.at);
    VPlan::Plan(steps)
}

/// Check spec of a frame.
pub fn check_spec(f: &VFrame, x: &VFacts) -> VCheck {
    let c = class(f.cls);
    let res = resisting(x.patient.as_ref());
    let mut spec = c.check.skill.map(|s| {
        let d = if res {
            c.check.resist_difficulty.unwrap_or(c.check.difficulty)
        } else {
            c.check.difficulty
        };
        let mut cs = CheckSpec::plain(s, d);
        if res {
            cs.versus = c.check.versus;
            cs.opponent = x.patient.as_ref().and_then(VPatient::actor);
        }
        cs
    });
    if c.check.kind == CheckKind::Sneak {
        if let Some(cs) = spec.as_mut() {
            cs.difficulty = if x.witnesses.iter().any(|w| w.sees) {
                Difficulty::VeryHard
            } else if x.place.lux.is_some_and(|l| l < DARK_LUX) {
                Difficulty::Easy
            } else if x.place.cover {
                Difficulty::Average
            } else {
                Difficulty::Hard
            };
        }
    }
    if f.cls == VCls::BreakFree && x.actor.bound {
        spec = c.check.bonds_skill.map(|s| {
            CheckSpec::plain(
                s,
                if x.actor.bound_firm {
                    c.check.bonds_difficulty.unwrap_or(Difficulty::Hard)
                } else {
                    Difficulty::Average
                },
            )
        });
    }
    VCheck {
        kind: c.check.kind,
        spec,
    }
}

/// Seconds = n x unit_s x mult; rounds, which last the same for every body, are divided by
/// max(0.05, pace). The other units are timed for the actor's body, so its slowness is in them already
/// (DECISIONS 64). A missing unit time is a contract gap.
pub fn cost(f: &VFrame, x: &VFacts) -> Result<VCost, Gap> {
    let c = class(f.cls);
    let (unit, mut n) = c.work;
    if f.cls == VCls::Bind && f.manner == Some(VManner::Legs) {
        n = BIND_LEGS_N;
    }
    let t = &x.timing;
    let need =
        |s: Option<f64>, act: TimedAct| s.ok_or_else(|| Gap::new("timing", &[timing_key(act)]));
    let unit_s = match unit {
        WorkUnit::Manual => need(t.manual_s, TimedAct::Take)?,
        WorkUnit::Door => {
            need(t.close_door_s, TimedAct::DoorClose)? + need(t.key_in_lock_s, TimedAct::KeyInLock)?
        }
        WorkUnit::Round => need(t.round_s, TimedAct::Round)?,
        WorkUnit::Step => need(t.step_s, TimedAct::Step { n: 1 })?,
    };
    let res = resisting(x.patient.as_ref());
    let mult = if res && unit == WorkUnit::Manual {
        RESIST_MULT
    } else {
        1.0
    };
    let pace = if unit == WorkUnit::Round && x.actor.pace.is_finite() {
        x.actor.pace.max(MIN_PACE)
    } else {
        1.0
    };
    let seconds = r2(n * unit_s * mult / pace);
    let present = x.patient.as_ref().is_some_and(|p| p.present);
    let met = if res && present {
        c.met_resisted.unwrap_or(c.met)
    } else {
        c.met
    };
    let process = c.process || x.step_s.is_some_and(|s| seconds > s);
    Ok(VCost {
        seconds,
        met,
        process,
        resisting: res,
    })
}

// ---------------------------------------------------------------------------------------------
// Signature (s13 3.3.8)
// ---------------------------------------------------------------------------------------------

/// The signature of an act for perception.
pub fn signature(f: &VFrame, x: &VFacts) -> Signature {
    let c = class(f.cls);
    let mut s = Signature {
        sight: Some(c.sig.sight),
        sound: c.sig.sound.map(|_| "struggle".to_string()),
        volume: c.sig.sound,
        victim_volume: c.sig.victim,
        loud: 0,
        stealth: false,
        low: false,
        threat: c.sig.threat,
    };
    if x.patient
        .as_ref()
        .is_some_and(|p| p.gagged || !p.conscious || !p.alive)
    {
        s.victim_volume = None;
    }
    if f.manner == Some(VManner::Quiet) && matches!(s.volume, Some(Volume::Normal | Volume::Loud)) {
        s.volume = Some(Volume::Undertone);
        s.low = true;
    }
    s.loud = match s.volume {
        None | Some(Volume::Whisper) => 0,
        Some(Volume::Undertone) | Some(Volume::Normal) => 1,
        Some(Volume::Loud) => 2,
        Some(Volume::Shout) => 3,
    };
    s
}

// ---------------------------------------------------------------------------------------------
// Offer (s13 3.3.9, with the fix of PY bug 6)
// ---------------------------------------------------------------------------------------------

/// Menu filter: may the actor be offered this class against this patient?
pub fn offer_ok(cls: VCls, x: &VFacts, p: Option<&VPatient>) -> bool {
    let a = &x.actor;
    let c = class(cls);
    let help = p.is_some_and(helpless);
    let alive = p.is_some_and(|p| p.alive);
    match c.offer {
        OfferKind::Never => false,
        OfferKind::Always => true,
        OfferKind::Helpless => help && alive,
        OfferKind::HelplessResistFree => help && alive && p.is_some_and(|p| p.conscious),
        OfferKind::Held => p.is_some_and(|p| p.held_by.contains(&a.id)) || help,
        OfferKind::Armed => p.is_some_and(|p| !p.armed.is_empty()) && help,
        OfferKind::Restrained => a.bound || !a.held_by.is_empty() || a.blind,
        // [NEW] PY bug 6: filtered by the actual context, not unconditionally true.
        OfferKind::Door => x
            .place
            .door
            .as_ref()
            .is_some_and(|d| d.state != DoorState::Locked),
        OfferKind::Barrier => p.is_some_and(|p| {
            (p.kind.doorish() || p.kind == PKind::Barrier)
                && p.door.as_ref().is_none_or(|d| d.state != DoorState::Open)
        }),
        OfferKind::Toxic => a.find(ThingProp::Toxic).is_some(),
    }
}

/// The violence menu over the patients the actor perceives: every class that passes the filter and the judge.
pub fn offer(x: &VFacts, patients: &[VPatient]) -> Vec<OfferRow> {
    let mut rows = Vec::new();
    for cls in VCls::ALL {
        let c = class(*cls);
        if !c.native {
            continue;
        }
        let targets: Vec<Option<&VPatient>> = if c.need_patient {
            patients.iter().map(Some).collect()
        } else {
            vec![None]
        };
        for p in targets {
            if !offer_ok(*cls, x, p) {
                continue;
            }
            let mut fx = x.clone();
            fx.patient = p.cloned();
            let f = VFrame::new(*cls, x.actor.id, p.map(|p| p.id.clone()));
            let v = judge(&f, &fx);
            if v.ok && v.delegate.is_none() {
                let score = match c.offer {
                    OfferKind::Restrained => 5,
                    OfferKind::Held | OfferKind::Armed => 3,
                    OfferKind::Always => 1,
                    _ => 2,
                };
                rows.push(OfferRow {
                    cls: format!("{FAMILY}.{}", cls.key()),
                    target: p.map(|p| p.id.clone()),
                    score,
                });
            }
        }
    }
    sort_offers(&mut rows);
    rows
}

impl std::fmt::Debug for dyn Physics + '_ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Physics")
    }
}

impl BlowPort for SimpleBlows<'_> {
    fn strike_wound(
        &self,
        _actor: ActorId,
        p: &VPatient,
        aim: Option<BodyPart>,
        weapon: WeaponClass,
        advantage: i32,
        key: &we_checks::dice::RollKey,
    ) -> Option<Blow> {
        let d6 = self.dice.map_or(3, |d| d.die(&key.sub("blow"), 6)) as i32;
        let bonus = match weapon {
            WeaponClass::Club | WeaponClass::Fist => 0,
            WeaponClass::Knife | WeaponClass::Spear => 1,
            WeaponClass::Sword => 2,
        };
        let armour = if p.armour { 2 } else { 0 };
        let sev = (d6 / 2 + advantage + bonus - armour).clamp(0, 5);
        let part = aim.unwrap_or(BodyPart::Chest);
        let kind = weapon.wound_kind();
        let wound = (sev > 0).then(|| WoundFx {
            part: Some(part),
            kind,
            severity: sev as u8,
            bleed_ml_min: if kind == WoundKind::Blunt {
                0.0
            } else {
                5.0 * f64::from(sev)
            },
            cause: "blow".into(),
        });
        let vital_part = matches!(part, BodyPart::Head | BodyPart::Neck | BodyPart::Chest);
        let vital = if sev >= 5 && vital_part {
            VitalStatus::Dead
        } else if sev >= 4 || (sev >= 3 && part == BodyPart::Head) {
            VitalStatus::Unconscious
        } else if sev > 0 {
            VitalStatus::Wounded
        } else {
            VitalStatus::Ok
        };
        let striker_wound = (p.armour && weapon == WeaponClass::Fist).then(|| WoundFx {
            part: Some(BodyPart::RightArm),
            kind: WoundKind::Blunt,
            severity: 1,
            bleed_ml_min: 0.0,
            cause: "knuckles".into(),
        });
        Some(Blow {
            wound,
            striker_wound,
            vital,
        })
    }
}
