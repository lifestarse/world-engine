//! Damage of a hit and its record, the attack ledger, applying wounds, bleeding, movement speed, initiative, turn budgets and standing up.

use super::*;

impl DamageRecord {
    pub fn attacker(&self) -> ActorId {
        self.core.attacker
    }

    pub fn defender(&self) -> ActorId {
        self.core.defender
    }

    pub fn wound(&self) -> Option<&Wound> {
        self.core.wound.as_ref()
    }

    pub fn striker_wound(&self) -> Option<&Wound> {
        self.core.striker_wound.as_ref()
    }

    pub fn energy_j(&self) -> f64 {
        self.core.energy_j
    }

    pub fn net_j(&self) -> f64 {
        self.core.net_j
    }

    pub fn absorbed_j(&self) -> f64 {
        self.core.absorbed_j
    }

    /// Content still matches its digest (corruption check).
    pub fn verify(&self) -> bool {
        self.core.fingerprint() == self.digest
    }

    pub fn digest(&self) -> Hash128 {
        self.digest
    }

    pub fn attack(&self) -> AttackId {
        self.core.attack
    }
}

impl AttackLedger {
    pub fn new() -> AttackLedger {
        AttackLedger::default()
    }

    /// Keep a record. A repeat of the same record is a no-op (false); a different record under the same
    /// id is refused.
    pub fn insert(&mut self, rec: AttackRecord) -> Result<bool, CheckError> {
        match self.records.get(&rec.core.id) {
            Some(old) if *old == rec => Ok(false),
            Some(_) => Err(CheckError::Mismatch("attack id")),
            None => {
                self.records.insert(rec.core.id, rec);
                Ok(true)
            }
        }
    }

    pub fn get(&self, id: AttackId) -> Option<&AttackRecord> {
        self.records.get(&id)
    }

    pub fn contains(&self, id: AttackId) -> bool {
        self.records.contains_key(&id)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Records in id order.
    pub fn iter(&self) -> impl Iterator<Item = &AttackRecord> {
        self.records.values()
    }

    /// Drop a record (e.g. once its damage is resolved and logged).
    pub fn remove(&mut self, id: AttackId) -> Option<AttackRecord> {
        self.records.remove(&id)
    }
}

impl Serialize for AttackLedger {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.records.values())
    }
}

impl<'de> Deserialize<'de> for AttackLedger {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let wires: Vec<AttackWire> = Vec::deserialize(d)?;
        let mut out = AttackLedger::new();
        for w in wires {
            let rec = AttackRecord {
                core: w.core,
                digest: w.digest,
            };
            if !rec.verify() {
                return Err(D::Error::custom(
                    "attack ledger: record digest does not match its content",
                ));
            }
            if rec.core.id != AttackId::derive((rec.core.key, rec.core.attacker, rec.core.defender))
            {
                return Err(D::Error::custom(
                    "attack ledger: record id does not match its exchange",
                ));
            }
            if out.records.insert(rec.core.id, rec).is_some() {
                return Err(D::Error::custom("attack ledger: duplicate attack id"));
            }
        }
        Ok(out)
    }
}

pub(super) fn exchange_key(rec: &AttackRecord) -> RollKey {
    RollKey::new(("damage", rec.core.attacker, rec.core.defender)).sub(rec.core.key)
}

impl Judge {
    /// `attack` that also keeps the record in the engine's ledger; returns its id (p6 8.1).
    #[allow(clippy::too_many_arguments)]
    pub fn attack_logged(
        &self,
        ledger: &mut AttackLedger,
        attacker: &Actor,
        defender: &Actor,
        weapon: &Weapon,
        src: &DiceSource,
        key: &RollKey,
        opts: &AttackOpts,
    ) -> Result<AttackId, CheckError> {
        let rec = self.attack(attacker, defender, weapon, src, key, opts)?;
        let id = rec.id();
        ledger.insert(rec)?;
        Ok(id)
    }

    /// Damage of the attack `id` kept in the engine's ledger (p6 8.1: damage takes an `AttackId`).
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_damage_by_id(
        &self,
        ledger: &AttackLedger,
        id: AttackId,
        attacker: &Actor,
        defender: &Actor,
        weapon: &Weapon,
        src: &DiceSource,
        armor: Option<&[ArmorLayer]>,
    ) -> Result<DamageRecord, CheckError> {
        let rec = ledger.get(id).ok_or(CheckError::Mismatch("attack id"))?;
        self.resolve_damage(rec, attacker, defender, weapon, src, armor)
    }

    /// Damage of a hit (p6 3.14). The record can only come from `attack` (no `Deserialize`), so it is
    /// genuine; it must still be intact and of this exact attacker, defender, weapon (fingerprint) and,
    /// if given, armour. The dice are keyed by the exchange.
    pub fn resolve_damage(
        &self,
        rec: &AttackRecord,
        attacker: &Actor,
        defender: &Actor,
        weapon: &Weapon,
        src: &DiceSource,
        armor: Option<&[ArmorLayer]>,
    ) -> Result<DamageRecord, CheckError> {
        if !rec.verify() {
            return Err(CheckError::Tampered);
        }
        if rec.core.attacker != attacker.id {
            return Err(CheckError::Mismatch("attacker"));
        }
        if rec.core.defender != defender.id {
            return Err(CheckError::Mismatch("defender"));
        }
        if rec.core.weapon != weapon.name || rec.core.weapon_print != weapon.print() {
            return Err(CheckError::Mismatch("weapon"));
        }
        if let Some(a) = armor {
            if armor_list(a) != rec.core.armor {
                return Err(CheckError::Mismatch("armor"));
            }
        }
        let mut core = DamageCore {
            attack: rec.core.id,
            attacker: rec.core.attacker,
            defender: rec.core.defender,
            wound: None,
            energy_j: 0.0,
            net_j: 0.0,
            absorbed_j: 0.0,
            striker_wound: None,
        };
        if let (true, Some(part)) = (rec.core.hit, rec.core.part) {
            let k = exchange_key(rec);
            let inp = DamageInput {
                weapon,
                part,
                impact_speed_m_s: rec.core.impact_speed_m_s,
                target_mass_kg: rec.core.target_mass_kg,
                attacker_mass_kg: rec.core.attacker_mass_kg,
                degree: rec.degree(),
                armor: &rec.core.armor,
            };
            let c = damage_calc(
                &self.rules,
                &inp,
                src.d100(&k.sub("dmg")),
                src.d100(&k.sub("vessel")),
                src.d100(&k.sub("vital")),
            );
            core.energy_j = c.energy_j;
            core.net_j = c.net_j;
            core.absorbed_j = c.absorbed_j;
            if c.severity > 0 {
                core.wound = Some(Wound {
                    id: WoundId::of_attack(rec.core.id),
                    part,
                    kind: c.kind,
                    severity: c.severity,
                    bleed_ml_min: wound_bleed_ml_min(c.severity, c.kind, part),
                    age_s: 0.0,
                });
            }
            if c.striker_severity > 0 {
                core.striker_wound = Some(Wound {
                    id: WoundId::striker_of_attack(rec.core.id),
                    part: STRIKER_PART,
                    kind: DamageKind::Blunt,
                    severity: c.striker_severity,
                    bleed_ml_min: wound_bleed_ml_min(
                        c.striker_severity,
                        DamageKind::Blunt,
                        STRIKER_PART,
                    ),
                    age_s: 0.0,
                });
            }
        }
        let digest = core.fingerprint();
        Ok(DamageRecord { core, digest })
    }

    /// \[NEW\] p6 8.9: expected outcome of a hit on a part, exact over the three independent dice
    /// (spread x vessel x vital, 100^3 faces) without enumerating them all. In `damage_calc` each of the
    /// vessel and vital dice enters only through a pass test `face <= threshold` whose threshold does not
    /// depend on the other die, so at each spread face the result takes at most four values (pass/fail
    /// of each), weighted by the product of the two pass shares.
    pub fn expected_damage(&self, inp: &DamageInput<'_>) -> ExpectedDamage {
        let mut out = ExpectedDamage {
            mean_energy_j: 0.0,
            mean_net_j: 0.0,
            severity_p: [0.0; 6],
        };
        for s in 1..=100u8 {
            for (c, p) in self.spread_outcomes(inp, s) {
                out.mean_energy_j += p * c.energy_j / 100.0;
                out.mean_net_j += p * c.net_j / 100.0;
                out.severity_p[usize::from(c.severity.min(5))] += p / 100.0;
            }
        }
        out
    }

    /// The (at most four) outcomes at one spread face with their probabilities over the vessel and vital
    /// faces. Face 1 is the "pass" representative and face 100 the "fail" one; the pass count of a die is
    /// read where its outcome matters (where it does not matter anywhere, its weights cannot change the
    /// result).
    pub(super) fn spread_outcomes(&self, inp: &DamageInput<'_>, s: u8) -> [(DamageCalc, f64); 4] {
        let calc = |e: u8, v: u8| damage_calc(&self.rules, inp, s, e, v);
        let count = |f: &dyn Fn(u8) -> DamageCalc| -> Option<usize> {
            let (pass, fail) = (f(1), f(100));
            (pass != fail).then(|| (1..=100u8).filter(|&x| f(x) == pass).count())
        };
        let ke = count(&|x| calc(x, 1))
            .or_else(|| count(&|x| calc(x, 100)))
            .unwrap_or(0);
        let kv = count(&|x| calc(1, x))
            .or_else(|| count(&|x| calc(100, x)))
            .unwrap_or(0);
        let (pe, pv) = (ke as f64 / 100.0, kv as f64 / 100.0);
        [
            (calc(1, 1), pe * pv),
            (calc(1, 100), pe * (1.0 - pv)),
            (calc(100, 1), (1.0 - pe) * pv),
            (calc(100, 100), (1.0 - pe) * (1.0 - pv)),
        ]
    }
}

/// Whether a wound brings its body down: severity >= 3 on a leg (it gives way under the weight) or the head.
pub fn knocks_down(part: BodyPart, severity: u8) -> bool {
    severity >= 3
        && matches!(
            part,
            BodyPart::LeftLeg | BodyPart::RightLeg | BodyPart::Head
        )
}

/// Apply a damage to its defender (idempotent by wound id). A wound that `knocks_down` leaves him prone.
pub fn apply_damage(defender: &Actor, dmg: &DamageRecord) -> Result<Actor, CheckError> {
    if !dmg.verify() {
        return Err(CheckError::Tampered);
    }
    if dmg.core.defender != defender.id {
        return Err(CheckError::Mismatch("defender"));
    }
    let Some(w) = &dmg.core.wound else {
        return Ok(defender.clone());
    };
    if defender.wounds.iter().any(|x| x.id == w.id) {
        return Ok(defender.clone());
    }
    let mut out = defender.clone();
    out.wounds.push(w.clone());
    if knocks_down(w.part, w.severity) {
        out = add_condition(&out, Condition::Prone, None, 1)?;
    }
    Ok(out)
}

/// Apply the striker's hand wound to the attacker (idempotent).
pub fn apply_striker_wound(attacker: &Actor, dmg: &DamageRecord) -> Result<Actor, CheckError> {
    if !dmg.verify() {
        return Err(CheckError::Tampered);
    }
    if dmg.core.attacker != attacker.id {
        return Err(CheckError::Mismatch("attacker"));
    }
    let mut out = attacker.clone();
    if let Some(w) = &dmg.core.striker_wound {
        if !out.wounds.iter().any(|x| x.id == w.id) {
            out.wounds.push(w.clone());
        }
    }
    Ok(out)
}

/// Blood lost by one wound over `dt` seconds from its current age, ml (closed form with clotting).
pub fn wound_loss_ml(w: &Wound, dt_s: f64) -> f64 {
    let rate = w.bleed_ml_min / 60.0;
    if !(rate > 0.0) {
        return 0.0;
    }
    match CLOT_TAU_S[usize::from(w.severity.min(5))] {
        None => rate * dt_s,
        Some(tau) => rate * tau * (math::exp(-w.age_s / tau) - math::exp(-(w.age_s + dt_s) / tau)),
    }
}

/// Bleeding over `dt_s` seconds (closed form, so two steps equal one step of their sum); wounds age.
/// A limb wound under a tourniquet (`Actor::wound_care`, we-body request 4) loses no blood.
pub fn advance_bleeding(actor: &Actor, dt_s: f64) -> Result<Actor, CheckError> {
    let dt = non_negative(dt_s, "seconds")?;
    let mut out = actor.clone();
    let mut lost = 0.0;
    for w in &mut out.wounds {
        let stopped = is_limb(w.part) && actor.wound_care.get(&w.id).is_some_and(|c| c.tourniquet);
        if !stopped {
            lost += wound_loss_ml(w, dt);
        }
        w.age_s += dt;
    }
    out.blood_lost_l = blood_volume_l(&out.body).min(out.blood_lost_l + lost / 1000.0);
    Ok(out)
}

/// Movement speed, m/s: 0 if grabbed or down; caps.speed * 7.5; x .15 prone.
pub fn effective_speed(actor: &Actor) -> f64 {
    if actor.has(Condition::Grabbed) || !can_act(actor) {
        return 0.0;
    }
    let v = capacities(actor).speed * REF_SPRINT_M_S;
    if actor.has(Condition::Prone) {
        v * PRONE_SPEED_SHARE
    } else {
        v
    }
}

/// Initiative (p6 3.14): `time_ms = 240/max(caps.reaction, .01) + (d - 50.5) * 4`, d keyed
/// `key.sub(("init", id))`; sorted by (cannot act, time, id) — independent of input order; lower first.
pub fn roll_initiative(actors: &[&Actor], src: &DiceSource, key: &RollKey) -> Vec<InitiativeRow> {
    let mut rows: Vec<InitiativeRow> = actors
        .iter()
        .map(|a| {
            let d = src.d100(&key.sub(("init", a.id)));
            let time_ms = REF_REACTION_MS / capacities(a).reaction.max(0.01)
                + (f64::from(d) - 50.5) * INITIATIVE_MS_PER_POINT;
            InitiativeRow {
                id: a.id,
                time_ms,
                die: d,
                can_act: can_act(a),
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        (!a.can_act)
            .cmp(&!b.can_act)
            .then(a.time_ms.total_cmp(&b.time_ms))
            .then(a.id.cmp(&b.id))
    });
    rows
}

/// A new turn: nothing if down or collapsed; else one action, one reaction and
/// `round3(effective_speed * round_s)` metres (adult 30: 21.9 m).
pub fn start_turn(actor: &Actor, round_s: f64) -> Result<Turn, CheckError> {
    let r = non_negative(round_s, "round_s")?;
    if !can_act(actor) || actor.exhausted_level() >= EXHAUSTED_MAX {
        return Ok(Turn {
            actor: actor.id,
            action: 0,
            reaction: 0,
            move_m: 0.0,
        });
    }
    Ok(Turn {
        actor: actor.id,
        action: 1,
        reaction: 1,
        move_m: math::round_to(effective_speed(actor) * r, 3),
    })
}

/// Spend from a turn; error when the budget is short. Actions and reactions spend whole units.
pub fn spend(turn: &Turn, what: Budget, amount: f64) -> Result<Turn, CheckError> {
    let amount = non_negative(amount, "amount")?;
    let mut out = turn.clone();
    match what {
        Budget::Move => {
            if turn.move_m < amount {
                return Err(CheckError::NotEnough(what));
            }
            out.move_m = math::round_to(turn.move_m - amount, 3);
        }
        Budget::Action | Budget::Reaction => {
            if amount.fract() != 0.0 {
                return Err(
                    InvalidInput::new("amount", InvalidReason::Other("whole units")).into(),
                );
            }
            let have = if what == Budget::Action {
                &mut out.action
            } else {
                &mut out.reaction
            };
            if f64::from(*have) < amount {
                return Err(CheckError::NotEnough(what));
            }
            *have -= amount as u8;
        }
    }
    Ok(out)
}

pub(super) fn has_working_leg(actor: &Actor) -> bool {
    let f = part_factors_of(actor);
    f[BodyPart::LeftLeg as usize].max(f[BodyPart::RightLeg as usize]) > 0.0
}

/// Stand up: costs half the round's upright movement; movement already spent stays spent. The dead,
/// held, collapsed and those with no working leg stay down (adult 30 at the start of a turn: 10.95 m left).
pub fn stand_up(actor: &Actor, turn: &Turn, round_s: f64) -> Result<(Actor, Turn), CheckError> {
    let r = non_negative(round_s, "round_s")?;
    if !actor.has(Condition::Prone)
        || !can_act(actor)
        || actor.has(Condition::Grabbed)
        || actor.exhausted_level() >= EXHAUSTED_MAX
        || !has_working_leg(actor)
    {
        return Ok((actor.clone(), turn.clone()));
    }
    let upright = remove_condition(actor, Condition::Prone);
    let full = effective_speed(&upright) * r;
    let prone_full = effective_speed(actor) * r;
    let left = if prone_full > 0.0 {
        math::clamp(turn.move_m / prone_full, 0.0, 1.0)
    } else {
        0.0
    };
    let mut t = turn.clone();
    t.move_m = math::round_to((left * full - full / 2.0).max(0.0), 3);
    Ok((upright, t))
}

// ------------------------------------------------------------------------------------------ damage

/// Contact-area density of a blunt blow: clamp((40/contact)^.25, .8, 1.5) for a true blunt weapon, else 1
/// (armour spreads a stopped missile; only a blunt face concentrates force).
pub(super) fn blunt_density(weapon: &Weapon) -> f64 {
    if weapon.kind == DamageKind::Blunt {
        blunt_face_density(weapon.contact_cm2)
    } else {
        1.0
    }
}

fn blunt_face_density(contact_cm2: f64) -> f64 {
    math::clamp(math::powf(40.0 / contact_cm2.max(0.01), 0.25), 0.8, 1.5)
}

/// Edge density of a cut or thrust: clamp((4/contact)^.25, .7, 1.6).
pub(super) fn edge_density(weapon: &Weapon) -> f64 {
    edge_face_density(weapon.contact_cm2)
}

fn edge_face_density(contact_cm2: f64) -> f64 {
    math::clamp(math::powf(4.0 / contact_cm2.max(0.01), 0.25), 0.7, 1.6)
}

/// \[NEW\] What a blow does to the trunk of a reference body, as an injury ratio: by it two things one could strike with
/// are compared.
pub fn blow_harm(kind: DamageKind, mass_kg: f64, speed_m_s: f64, contact_cm2: f64) -> f64 {
    let density = match kind {
        DamageKind::Blunt => blunt_face_density(contact_cm2),
        _ => edge_face_density(contact_cm2),
    };
    let energy = kinetic_energy_j(mass_kg, speed_m_s);
    injury_ratio(energy, BodyPart::Chest, kind, density, REF_MASS_KG)
}

/// Body-size factor: clamp((mass/70)^(2/3), .1, 1.2).
pub fn size_factor(mass_kg: f64) -> f64 {
    math::clamp(math::powf(mass_kg / REF_MASS_KG, 2.0 / 3.0), 0.1, 1.2)
}

/// \[NEW\] Injury ratio of a net energy on a part for any source (falls, crushes, hazards): blunt against
/// BLUNT_TOLERANCE_J, cut/pierce against TOLERANCE_J * KIND_FACTOR, scaled by `density` and body size.
pub fn injury_ratio(
    net_j: f64,
    part: BodyPart,
    kind: DamageKind,
    density: f64,
    target_mass_kg: f64,
) -> f64 {
    let size = size_factor(target_mass_kg);
    match kind {
        DamageKind::Blunt => net_j * density / (BLUNT_TOLERANCE_J[part as usize] * size),
        k => net_j * density / (TOLERANCE_J[part as usize] * KIND_FACTOR[k.index()] * size),
    }
}

/// Energy reaching the body as a bruise when nothing penetrates.
pub(super) fn blunt_net(energy: f64, kind: DamageKind, layers: &[&ArmorLayer]) -> f64 {
    if kind != DamageKind::Blunt || layers.iter().any(|a| a.rigid) {
        return energy * BLUNT_TRANSFER;
    }
    let soft: f64 = layers
        .iter()
        .map(|a| a.absorb_j[DamageKind::Blunt.index()])
        .sum();
    (energy - soft).max(energy * BLUNT_TRANSFER)
}

/// The damage formula of p6 3.14 `resolve_damage` for given faces of the spread, vessel and vital dice.
pub fn damage_calc(
    rules: &Rules,
    inp: &DamageInput<'_>,
    spread_roll: u8,
    vessel_roll: u8,
    vital_roll: u8,
) -> DamageCalc {
    let w = inp.weapon;
    let part = inp.part;
    let pi = part as usize;
    let spread = 0.85 + 0.3 * f64::from(spread_roll.clamp(1, 100) - 1) / 99.0;
    let energy =
        kinetic_energy_j(w.mass_kg, inp.impact_speed_m_s) * spread * degree_bonus(inp.degree);
    let layers: Vec<&ArmorLayer> = inp.armor.iter().filter(|a| a.covers(part)).collect();
    let absorbed: f64 = layers.iter().map(|a| a.absorb_j[w.kind.index()]).sum();
    let bnet = blunt_net(energy, w.kind, &layers);
    let br = injury_ratio(
        bnet,
        part,
        DamageKind::Blunt,
        blunt_density(w),
        inp.target_mass_kg,
    );
    let mut sev = grade(br);
    if rules.blunt_cap && sev > BLUNT_MAX_SEVERITY[pi].min(4) {
        let vital = sev >= 5
            && BLUNT_MAX_SEVERITY[pi] >= 5
            && f64::from(vital_roll) <= 100.0 * VESSEL_CHANCE[pi] * (br / 4.0).min(1.0);
        sev = if vital { 5 } else { 4 };
    }
    let (mut net, mut kind) = (bnet, DamageKind::Blunt);
    if w.kind != DamageKind::Blunt && energy > absorbed {
        let pen_net = energy - absorbed;
        let r = injury_ratio(pen_net, part, w.kind, edge_density(w), inp.target_mass_kg);
        let mut pen = grade(r).min(4);
        if r >= 1.0 && f64::from(vessel_roll) <= 100.0 * VESSEL_CHANCE[pi] * (r / 4.0).min(1.0) {
            pen = 5;
        }
        if pen >= sev {
            net = pen_net;
            kind = w.kind;
            sev = pen;
        }
    }
    let mut striker = 0;
    if w.bare_hand && layers.iter().any(|a| a.rigid) {
        let e = energy * (1.0 - BLUNT_TRANSFER);
        striker = grade(injury_ratio(
            e,
            STRIKER_PART,
            DamageKind::Blunt,
            blunt_density(w),
            inp.attacker_mass_kg,
        ));
        if rules.blunt_cap {
            striker = striker.min(BLUNT_MAX_SEVERITY[STRIKER_PART as usize].min(4));
        }
    }
    DamageCalc {
        energy_j: energy,
        net_j: net,
        absorbed_j: energy.min(absorbed),
        kind,
        severity: sev,
        striker_severity: striker,
    }
}
