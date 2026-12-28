//! Catalog additions and armour lookup, the attack roll with its strike speed, defence and hit location, and the attack record.

use super::*;

impl Catalog {
    pub fn armor_layer(&self, name: &str) -> Result<&ArmorLayer, CheckError> {
        self.armor.get(name).ok_or_else(|| CheckError::UnknownEntry(name.to_string()))
    }

    pub fn add_weapon(&mut self, w: Weapon) -> Result<(), CheckError> {
        w.validate()?;
        self.weapons.insert(w.name.clone(), w);
        Ok(())
    }

    pub fn add_armor(&mut self, a: ArmorLayer) -> Result<(), CheckError> {
        a.validate()?;
        self.armor.insert(a.name.clone(), a);
        Ok(())
    }

    /// Load extra rows: `{"weapons": [...], "armor": [...]}`, validated, added (same name replaces).
    pub fn load_json(&mut self, text: &str) -> Result<(), CheckError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Extra {
            #[serde(default)]
            weapons: Vec<Weapon>,
            #[serde(default)]
            armor: Vec<ArmorLayer>,
        }
        let e: Extra = serde_json::from_str(text).map_err(|e| CheckError::Catalog(e.to_string()))?;
        for w in e.weapons {
            self.add_weapon(w)?;
        }
        for a in e.armor {
            self.add_armor(a)?;
        }
        Ok(())
    }
}

impl Defense {
    pub fn skill(self) -> Option<SkillId> {
        match self {
            Defense::None => None,
            Defense::Dodge => Some(SkillId::DODGE),
            Defense::Parry => Some(SkillId::PARRY),
        }
    }
}

pub(super) fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl AttackRecord {
    pub(super) fn seal(core: AttackCore) -> AttackRecord {
        let digest = core.fingerprint();
        AttackRecord { core, digest }
    }

    /// Content still matches its digest (corruption / replay-audit check, not an anti-forgery MAC).
    pub fn verify(&self) -> bool {
        self.core.fingerprint() == self.digest
    }

    /// The content digest (p6 8.1 `ResultDigest`).
    pub fn digest(&self) -> Hash128 {
        self.digest
    }

    pub fn id(&self) -> AttackId {
        self.core.id
    }

    pub fn key(&self) -> RollKey {
        self.core.key
    }

    pub fn attacker(&self) -> ActorId {
        self.core.attacker
    }

    pub fn defender(&self) -> ActorId {
        self.core.defender
    }

    pub fn weapon(&self) -> &str {
        &self.core.weapon
    }

    pub fn weapon_print(&self) -> Hash128 {
        self.core.weapon_print
    }

    pub fn armor(&self) -> &[ArmorLayer] {
        &self.core.armor
    }

    pub fn aim(&self) -> Option<BodyPart> {
        self.core.aim
    }

    pub fn hit(&self) -> bool {
        self.core.hit
    }

    pub fn part(&self) -> Option<BodyPart> {
        self.core.part
    }

    pub fn attack_check(&self) -> Option<&CheckResult> {
        self.core.attack.as_ref()
    }

    pub fn defense_check(&self) -> Option<&CheckResult> {
        self.core.defense.as_ref()
    }

    pub fn reason(&self) -> Option<AttackReason> {
        self.core.reason
    }

    pub fn impact_speed_m_s(&self) -> f64 {
        self.core.impact_speed_m_s
    }

    pub fn target_mass_kg(&self) -> f64 {
        self.core.target_mass_kg
    }

    pub fn distance_m(&self) -> f64 {
        self.core.distance_m
    }

    /// Degree of the attack check (Impossible if none was rolled).
    pub fn degree(&self) -> Degree {
        self.core.attack.as_ref().map_or(Degree::Impossible, |c| c.degree())
    }
}

/// Order-independent armour list: sorted by fingerprint.
pub(super) fn armor_list(armor: &[ArmorLayer]) -> Vec<ArmorLayer> {
    let mut v: Vec<(String, ArmorLayer)> = armor.iter().map(|a| (a.fingerprint().hex(), a.clone())).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.into_iter().map(|(_, a)| a).collect()
}

/// Strike speed: nominal for stored energy, else nominal * sqrt(clamp(strength, 0, 1.3)) (work = force x stroke).
pub fn strike_speed(attacker: &Actor, weapon: &Weapon) -> f64 {
    match weapon.powered {
        Power::Stored => weapon.speed_m_s,
        Power::Body => weapon.speed_m_s * math::sqrt(math::clamp(capacities(attacker).strength, 0.0, 1.3)),
    }
}

/// Hit location from a d100 face: walk the parts in order accumulating hit shares.
pub fn pick_part(body: &Body, roll: u8) -> BodyPart {
    let shares = hit_shares(body);
    let mut edge = 0.0;
    for p in BodyPart::ALL {
        edge += shares[p as usize];
        if f64::from(roll) <= edge {
            return p;
        }
    }
    BodyPart::RightLeg
}

pub(super) fn reaction_s(caps_reaction: f64) -> f64 {
    REF_REACTION_MS / caps_reaction.max(0.01) / 1000.0
}

/// Why this defence cannot even be tried against a missile, or None.
#[allow(clippy::too_many_arguments)]
pub(super) fn defense_block(
    rules: &Rules,
    defender: &Actor,
    weapon: &Weapon,
    distance: f64,
    defense: Defense,
    anticipated: bool,
    v0: f64,
    v_impact: f64,
) -> Option<AttackReason> {
    if defense == Defense::Parry {
        return Some(AttackReason::CannotParryMissile);
    }
    if anticipated {
        return None;
    }
    let caps = capacities(defender);
    if caps.vision <= 0.0 {
        return Some(AttackReason::CannotSeeMissile);
    }
    let (v_check, flight_s) = if rules.missile_impact_timing {
        let mean = (v0 + v_impact) / 2.0;
        (v_impact, if mean > 0.0 { distance / mean } else { f64::INFINITY })
    } else {
        (weapon.speed_m_s, if weapon.speed_m_s > 0.0 { distance / weapon.speed_m_s } else { f64::INFINITY })
    };
    if v_check > FAST_MISSILE_M_S || flight_s < reaction_s(caps.reaction) {
        return Some(AttackReason::TooFastToReact);
    }
    None
}

impl Judge {
    /// Resolve whether and where a blow lands (p6 3.14 `attack`). Damage is a separate step.
    pub fn attack(
        &self,
        attacker: &Actor,
        defender: &Actor,
        weapon: &Weapon,
        src: &DiceSource,
        key: &RollKey,
        opts: &AttackOpts,
    ) -> Result<AttackRecord, CheckError> {
        weapon.validate()?;
        for a in &opts.armor {
            a.validate()?;
        }
        let ranged = weapon.is_ranged();
        let distance = match opts.distance_m {
            Some(d) => non_negative(d, "distance_m")?,
            None if ranged => 1.0,
            None => weapon.reach().min(0.5),
        };
        let v0 = strike_speed(attacker, weapon);
        let impact = v0 * math::exp(-weapon.drag_per_m * distance);
        let mut core = AttackCore {
            id: AttackId::derive((*key, attacker.id, defender.id)),
            key: *key,
            attacker: attacker.id,
            defender: defender.id,
            weapon: weapon.name.clone(),
            weapon_print: weapon.print(),
            armor: armor_list(&opts.armor),
            aim: opts.aim,
            hit: false,
            part: None,
            attack: None,
            defense: None,
            reason: None,
            impact_speed_m_s: impact,
            target_mass_kg: defender.body.mass_kg,
            attacker_mass_kg: attacker.body.mass_kg,
            distance_m: distance,
        };
        if !ranged && distance > weapon.reach() {
            core.reason = Some(AttackReason::OutOfReach);
            return Ok(AttackRecord::seal(core));
        }
        if let (true, Some(max)) = (ranged, weapon.max_range()) {
            if distance > max {
                core.reason = Some(AttackReason::OutOfRange);
                return Ok(AttackRecord::seal(core));
            }
        }
        let (mut adv, mut dis) = (opts.advantage, opts.disadvantage);
        if defender.has(Condition::Prone) {
            if ranged {
                dis = dis.saturating_add(1);
            } else {
                adv = adv.saturating_add(1);
            }
        }
        if defender.has(Condition::Blinded) || defender.has(Condition::Grabbed) || !can_act(defender) {
            adv = adv.saturating_add(1);
        }
        let mut modifier = opts.aim.map_or(0.0, |p| AIM_PENALTY[p as usize]);
        if let Some(range) = weapon.range_m {
            if distance > range {
                modifier -= 10.0 * math::log2(distance / range);
            }
        }
        let ctx = CheckCtx {
            tool: Some(Tool::new(weapon.quality, &[weapon.skill])),
            env: opts.env.clone(),
            advantage: adv,
            disadvantage: dis,
            modifier,
            ..CheckCtx::default()
        };
        let a = self.check(attacker, weapon.skill, src, &key.sub("atk"), &ctx)?;
        let mut hit = a.success();
        if let (true, Some(dskill)) = (hit, opts.defense.skill()) {
            if can_act(defender) {
                let blocked = if ranged {
                    defense_block(&self.rules, defender, weapon, distance, opts.defense, opts.anticipated, v0, impact)
                } else {
                    None
                };
                if let Some(b) = blocked {
                    core.reason = Some(b);
                } else {
                    let speed_for_mod = if self.rules.missile_impact_timing { impact } else { weapon.speed_m_s };
                    let dmod = match (ranged, speed_for_mod > FAST_MISSILE_M_S) {
                        (false, _) => 0.0,
                        (true, true) => -60.0,
                        (true, false) => -25.0,
                    };
                    let dctx = CheckCtx { env: opts.env.clone(), modifier: dmod, disadvantage: opts.defense_disadvantage, ..CheckCtx::default() };
                    let d = self.check(defender, dskill, src, &key.sub("def"), &dctx)?;
                    hit = opposed(&a, &d, true).active_won;
                    core.defense = Some(d);
                }
            }
        }
        core.attack = Some(a);
        core.hit = hit;
        if hit {
            core.part = Some(match opts.aim {
                Some(p) => p,
                None => pick_part(&defender.body, src.d100(&key.sub(("loc", attacker.id, defender.id)))),
            });
        }
        Ok(AttackRecord::seal(core))
    }
}

