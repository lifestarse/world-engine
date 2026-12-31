//! Acts on a body (food, drugs, sleep, harm, aid, fear, rescue, illness, strikes), its growth, and movement, speech, hold and timing views.

use super::*;

impl Body {
    /// Fall from height onto a surface under gravity 'g', m/s2.
    pub fn fall(
        &mut self,
        height_m: f64,
        surface: crate::injury::FallSurface,
        g: f64,
        out: &mut Vec<BodyEvent>,
    ) -> crate::injury::FallResult {
        let r = crate::injury::fall(
            &self.phys,
            height_m,
            surface,
            g,
            None,
            &self.dice(),
            &self.key().sub(("fall", self.ms_key())),
            self.now(),
        );
        if let Some(w) = r.wound.clone() {
            self.add_wound(w, out);
        }
        if !self.posture.is_lying() {
            self.posture = Posture::LieDown;
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(BodyEventKind::Prone, Some(Cause::Fall), self.t_s);
        }
        r
    }

    /// Burn by a radiant flux over exposed parts.
    pub fn burn(
        &mut self,
        flux_kw_m2: f64,
        seconds: f64,
        parts: &[BodyPart],
        side_share: f64,
        out: &mut Vec<BodyEvent>,
    ) -> crate::injury::BurnResult {
        let r = crate::injury::burn(
            &self.phys,
            flux_kw_m2,
            seconds,
            parts,
            side_share,
            &self.key().sub(("burn", self.ms_key())),
            self.now(),
        );
        for w in r.wounds.clone() {
            self.add_wound(w, out);
        }
        if r.burn_shock {
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(BodyEventKind::BurnShock, Some(Cause::Burn), self.t_s);
        }
        r
    }

    /// First aid with a degree the caller already rolled: press (PRESS_FACTOR 0.2), bandage (degree; severity-5
    /// floor), tourniquet (all wounds on the limb), legs up. See care::aid_by for the helper's own check.
    pub fn aid(
        &mut self,
        kind: we_contracts::scales::AidKind,
        wound: Option<WoundId>,
        degree: we_core::scale::Degree,
    ) -> bool {
        use we_contracts::scales::AidKind;
        match kind {
            AidKind::LegsUp => {
                self.lie_down_forced();
                self.legs_till_s = self.t_s + crate::care::LEGS_UP_S;
                self.blood.legs_up = self.posture.is_lying();
                self.blood.legs_up
            }
            _ => {
                let Some(id) = wound else { return false };
                let Some(w) = self.wounds.iter().find(|w| w.id == id) else {
                    return false;
                };
                let (on_limb, part) = (w.on_limb(), w.part);
                match kind {
                    AidKind::Press => {
                        self.press.insert(id, crate::bleeding::PRESS_FACTOR);
                        true
                    }
                    AidKind::Bandage => self.apply_bandage(id, degree),
                    AidKind::Tourniquet => on_limb && self.tourniquet_part(part),
                    AidKind::Clean => self.clean_wound(id, degree),
                    AidKind::Debride => self.apply_debride(id, degree),
                    AidKind::ReleaseTourniquet => {
                        self.release_tourniquet_part(part);
                        true
                    }
                    AidKind::LegsUp => true,
                }
            }
        }
    }

    /// Surgical care of a wound (stops sepsis progression, best healing).
    pub fn surgery(&mut self, id: WoundId) -> bool {
        match self.wounds.iter_mut().find(|w| w.id == id) {
            Some(w) => {
                w.treated = we_contracts::scales::Treatment::Surgical;
                w.cleaned = true;
                w.bleed_ml_min = 0.0;
                true
            }
            None => false,
        }
    }

    pub fn release_tourniquet(&mut self, id: WoundId) {
        if let Some(w) = self.wounds.iter_mut().find(|w| w.id == id) {
            w.tourniquet_s = None;
        }
    }

    /// Chest compression (crush, choke): ventilation share for seconds.
    pub fn compress_chest(&mut self, vent: f64, seconds: f64) {
        self.asph.compress(vent, seconds);
    }

    /// Fear from a save (s06 3.17).
    pub fn fear(&mut self, state: FearState, p: &BodyParams) {
        let t = self.t_s;
        self.arousal.apply_fear(state, t, p);
    }

    /// A faint laid on by a fight (w3 3.15 body_faint): unconscious at the body clock from `cause` (Shock for a
    /// failed shock save, Asphyxia for a choke), the Faint event goes to `out`; the unconscious time starts at
    /// `FIGHT_FAINT_ON_S` so the body counts as out before its next step. False when the body was not conscious
    /// (nothing changes).
    pub fn faint_from_fight(&mut self, cause: LocCause, out: &mut Vec<BodyEvent>) -> bool {
        if !self.vit.alive || !self.vit.conscious() {
            return false;
        }
        let at = self.t_s;
        self.vit.faint(
            cause,
            &mut Sink {
                epoch: self.epoch,
                out,
            },
            at,
        );
        self.vit.unconscious_s = FIGHT_FAINT_ON_S;
        true
    }

    /// The fight's faint ends (w3 3.15 body_faint: a shock save that held, a choked-out body that came to): the
    /// body wakes with a Woke event in `out` (cause Shock after a shock faint, Breathing after a choke). Only
    /// these two faints are ended. A body its blood loss keeps down does not wake: its faint goes on as a
    /// blood-loss faint, which ends when the blood is back. True only when the body woke.
    /// The end of an asphyxia faint is the end of its hypoxia debt (s06 3.11: that faint lasts until the debt is
    /// 0), so the fight's shorter wait settles the debt too: a body left awake above the faint line would not faint
    /// from the next choke.
    pub fn wake_from_fight(&mut self, out: &mut Vec<BodyEvent>) -> bool {
        if !self.vit.alive {
            return false;
        }
        let cause = match self.vit.loc_cause {
            Some(LocCause::Shock) => Cause::Shock,
            Some(LocCause::Asphyxia) => Cause::Breathing,
            _ => return false,
        };
        if cause == Cause::Breathing {
            self.asph.hypoxia_s = 0.0;
            // With no debt and no load the asphyxia step leaves the airway alone, so it is opened here.
            if self.asph.crush.is_none() && !self.water.in_water {
                self.airway = AirwayState::Normal;
            }
        }
        let (at, blood_down) = (self.t_s, self.blood.keeps_down(self.blood_volume_l()));
        self.vit.end_faint(
            blood_down,
            cause,
            &mut Sink {
                epoch: self.epoch,
                out,
            },
            at,
        )
    }

    /// A death in a fight (w3 3.15): the body dies of `cause` at its clock, the Death event goes to `out`. False
    /// when it was dead already (nothing changes).
    pub fn die_from_fight(&mut self, cause: DeathCause, out: &mut Vec<BodyEvent>) -> bool {
        if !self.vit.alive {
            return false;
        }
        let at = self.t_s;
        self.vit.die(
            cause,
            &mut Sink {
                epoch: self.epoch,
                out,
            },
            at,
        );
        true
    }

    /// Someone holds this body up in water for the next step. Only for a body that is in water already (s06 3.10,
    /// checked by `care::hold_in_water`): entering water starts a new immersion, which nobody holds yet.
    pub fn hold_in_water(&mut self, by: Option<ActorId>) {
        self.water.held_by = by;
    }

    /// Rescue from water arrest: resuscitation roll; on success the body lives with after-drowning mods.
    pub fn rescue(&mut self, out: &mut Vec<BodyEvent>) -> Option<crate::water::Resuscitation> {
        if !self.water.arrest && self.water.under_s <= 0.0 {
            return None;
        }
        let limit = crate::water::apnea_s(1.0, 0.0, self.profile.apnea_trained);
        let r = resuscitate(
            self.water.under_s,
            self.water.water_c,
            limit,
            &self.dice(),
            &self.key(),
        );
        let at = self.t_s;
        let mut sink = Sink {
            epoch: self.epoch,
            out,
        };
        if self.water.arrest {
            if r.alive && !self.vit.death_reported {
                self.vit.alive = true;
                self.vit.death_cause = None;
                self.water.arrest = false;
                self.water.hypoxic_s = 0.0;
                self.vit.wake(Cause::Rescued, &mut sink, at);
            } else {
                self.vit.die(DeathCause::Drowning, &mut sink, at);
            }
        }
        if let Some((secs, speech, endur, strength, cog)) = after_mods(r.grade) {
            let mut m = caps_one();
            m.speech = speech;
            m.endurance = endur;
            m.strength = strength;
            m.cognition = cog;
            self.mods.retain(|x| x.name != ModName::AfterDrowning);
            self.mods.push(Mod {
                name: ModName::AfterDrowning,
                until_s: Some(at + secs),
                mult: m,
                cough: true,
            });
        }
        Some(r)
    }

    /// `expose_on` in a day of 24 h (`StepCtx::default`) after so many days of closeness with the sick, with dice of this
    /// very moment.
    pub fn expose(&mut self, id: IllnessId, close_days: f64, p: &BodyParams) -> bool {
        let Some(spec) = p.illnesses.get(&id) else {
            return false;
        };
        let met = crate::contagion::hazard(spec, close_days, 1.0);
        self.expose_on(id, met, self.ms_key(), StepCtx::default().day_min, p)
    }

    /// \[NEW\] What a body met of a germ in a day (`contagion::hazard` and `contagion::met` for a sound body): one roll whether
    /// it catches it, on a planet whose day has 'day_min' minutes. The dice are those of 'day': the same day asked twice
    /// answers the same.
    pub fn expose_on(
        &mut self,
        id: IllnessId,
        met: f64,
        day: i64,
        day_min: f64,
        p: &BodyParams,
    ) -> bool {
        let dice = self.dice();
        let key = self.key().sub(("expose", day));
        self.catch(id, met, day_min, p, &dice, &key)
    }

    /// The body as a save against a disease reads it: with the strength it has at noon.
    fn noon_sheet(&self, day_min: f64, p: &BodyParams) -> Actor {
        self.actor_sheet(
            &StepCtx {
                day_min,
                local_min: 0.5 * day_min,
            },
            p,
        )
    }

    /// What is left of the safety of this body from an illness it had, 0..=1.
    fn safe_from(&self, id: IllnessId, spec: &IllnessSpec) -> f64 {
        self.immune
            .get(&id)
            .map_or(0.0, |until| spec.protection(*until, self.now_min()))
    }

    /// One roll against a germ met: the weak catch it more easily (`contagion::hazard`), who had it less, by what is left of
    /// his safety. A save says how bad it is (`save_of`).
    pub(super) fn catch(
        &mut self,
        id: IllnessId,
        met: f64,
        day_min: f64,
        p: &BodyParams,
        dice: &DiceSource,
        key: &RollKey,
    ) -> bool {
        let Some(spec) = p.illnesses.get(&id) else {
            return false;
        };
        let open = 1.0 - self.safe_from(id, spec);
        if self.illnesses.iter().any(|i| i.id == id) || !(met * open > 0.0) {
            return false;
        }
        let u = dice.unit(&key.sub(("catch", id)));
        // Nobody catches more than twice what a sound body does: most days need no look at his strength.
        if u >= 1.0 - we_core::math::exp(-2.0 * met * open) {
            return false;
        }
        let sheet = self.noon_sheet(day_min, p);
        let weak = 2.0
            - we_checks::actor::capacities(&sheet)
                .endurance
                .clamp(0.0, 1.0);
        if u >= 1.0 - we_core::math::exp(-weak * met * open) {
            return false;
        }
        let severe = Self::save_of(sheet, id, spec, open, dice, key);
        self.start_illness(id, spec, severe, dice, key);
        true
    }

    /// Whether an illness turns severe in this body: its save against the harm of the germ, less what is left of its safety.
    fn save_of(
        mut sheet: Actor,
        id: IllnessId,
        spec: &IllnessSpec,
        open: f64,
        dice: &DiceSource,
        key: &RollKey,
    ) -> bool {
        // The safety is in the harm already, and a part of it is no whole one.
        sheet.body.immunity.remove(&id);
        Judge::standard()
            .save_disease(
                &sheet,
                id,
                spec.virulence * open,
                dice,
                &key.sub(("disease", id)),
            )
            .is_ok_and(|r| r.effect == we_checks::saves::SaveEffect::Severe)
    }

    fn start_illness(
        &mut self,
        id: IllnessId,
        spec: &IllnessSpec,
        severe: bool,
        dice: &DiceSource,
        key: &RollKey,
    ) {
        let days = illness_days(spec, dice.unit(&key.sub(("days", id))));
        self.illnesses.push(Illness {
            id,
            since: self.now_min(),
            days,
            severe,
        });
    }

    /// \[NEW\] An illness the world has decided on. 'severe' None: a save decides how bad it is, not whether he is ill.
    /// False: he has it already, is wholly safe from it, is dead, or the table has no such row.
    pub fn fall_ill(
        &mut self,
        id: IllnessId,
        severe: Option<bool>,
        day: i64,
        day_min: f64,
        p: &BodyParams,
    ) -> bool {
        let Some(spec) = p.illnesses.get(&id) else {
            return false;
        };
        let open = 1.0 - self.safe_from(id, spec);
        if !self.vit.alive || self.illnesses.iter().any(|i| i.id == id) || open <= 0.0 {
            return false;
        }
        let dice = self.dice();
        let key = self.key().sub(("fall_ill", day));
        let severe = match severe {
            Some(s) => s,
            None => {
                let sheet = self.noon_sheet(day_min, p);
                Self::save_of(sheet, id, spec, open, &dice, &key)
            }
        };
        self.start_illness(id, spec, severe, &dice, &key);
        true
    }

    /// \[NEW\] A bad meal begins its course. False, and nothing kept: a number of it is no number, or no time at all.
    pub fn eat_poison(&mut self, c: FoodPoisoning) -> bool {
        let fit = [c.from_min, c.onset_min, c.duration_min, c.fluid_ml]
            .iter()
            .all(|x| x.is_finite())
            && c.duration_min > 0.0
            && c.onset_min >= 0.0
            && c.fluid_ml >= 0.0;
        if fit {
            self.poisonings.push(c);
        }
        fit
    }

    /// Row of the poisoning eaten last; the later row at a tie.
    fn latest_poison_row(&self) -> Option<usize> {
        self.poisonings
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.from_min.total_cmp(&b.1.from_min).then(a.0.cmp(&b.0)))
            .map(|(i, _)| i)
    }

    /// \[NEW\] The food poisoning eaten last.
    pub fn latest_poisoning(&self) -> Option<&FoodPoisoning> {
        self.latest_poison_row().map(|i| &self.poisonings[i])
    }

    /// \[NEW\] The share 0..1 of the last bad meal that leaves the body (vomited in time, bound by charcoal): the course
    /// is shorter and weaker by it, the whole share ends it. False when there is none.
    pub fn cut_poison(&mut self, share: f64) -> bool {
        let Some(i) = self.latest_poison_row() else {
            return false;
        };
        let k = 1.0 - share.clamp(0.0, 1.0);
        if k == 0.0 {
            self.poisonings.remove(i);
        } else {
            let c = &mut self.poisonings[i];
            c.fluid_ml *= k;
            c.duration_min *= k;
        }
        true
    }

    /// \[NEW\] The world went on by 'minutes' and this body did not (a healthy body at rest is not stepped): its
    /// immunities run on, and it ate and drank what it spent, grew and carried by (`Reserves::pass_fed`).
    pub fn pass_rested(&mut self, minutes: f64) {
        if !(minutes > 0.0) {
            return;
        }
        if self.vit.alive {
            (self.needs.reserves).pass_fed(
                minutes,
                self.extra_kcal_day,
                crate::needs::EARTH_DAY_MIN,
            );
            self.sync_mass();
        }
        let now = self.now_min();
        for until in self.immune.values_mut().flatten() {
            *until -= minutes;
        }
        self.immune.retain(|_, until| until.is_none_or(|u| u > now));
    }

    /// Mover view for locomotion (s06 3.7) from the current capacities.
    ///
    /// Spent effort counts once: `speed_cap` is the speed capacity without `effort_mods`, because the
    /// formulas of s06 3.6 and 3.7 multiply by `effort_speed` themselves (also the speeds that water
    /// limits and the power of a drag). `caps().speed` is `speed_cap * effort_speed`. `strength` holds
    /// the effort already, so `max_force_n` gets the factor 1.
    pub fn mover_view(
        &self,
        load_kg: f64,
        ctx: &StepCtx,
        p: &BodyParams,
    ) -> crate::locomotion::MoverView {
        let mut effort = exertion::effort_mods(self.effort.frac(), p);
        let effort_speed = std::mem::replace(&mut effort.speed, 1.0);
        let c = full_caps(
            &self.phys,
            &self.wounds,
            &self.profile.old_wounds,
            &self.lost_parts,
            self.blood.lost_l,
            &self.state_mult_x(ctx, p, true, &effort),
        );
        let healthy = Capacities::of_body(&self.phys);
        crate::locomotion::MoverView {
            age: self.profile.age,
            height_m: self.profile.cm / 100.0,
            mass_kg: self.profile.kg,
            speed_cap: c.speed,
            healthy_speed_cap: healthy.speed,
            effort_speed,
            lying: self.posture.is_lying(),
            agility: c.agility,
            strength: c.strength,
            swim_skill: self.profile.swim,
            load_frac: load_kg / self.profile.kg.max(1.0),
            pace: self.profile.pace,
        }
    }

    /// Speech budget of the body for a window (s06 3.22).
    pub fn speech_budget(
        &self,
        seconds: f64,
        volume: we_contracts::scales::Volume,
        ctx: &StepCtx,
        p: &BodyParams,
    ) -> we_contracts::body::SpeechBudget {
        // Effective severity of the volume cap eases with healing of each wound on the part.
        let sev = |part: BodyPart| {
            self.wounds
                .iter()
                .filter(|w| w.part == part)
                .map(|w| (f64::from(w.severity) * (1.0 - w.healed.clamp(0.0, 1.0))).ceil() as u8)
                .max()
                .unwrap_or(0)
        };
        // Blended factor of each wound on the part (full factor + healed share toward 1); worst one wins.
        let mult = |part: BodyPart, table: &[f64; 4]| -> f64 {
            self.wounds
                .iter()
                .filter(|w| w.part == part)
                .map(|w| {
                    let full = crate::speech::sev_mult(table, w.severity);
                    full + (1.0 - full) * w.healed.clamp(0.0, 1.0)
                })
                .fold(1.0, f64::min)
        };
        let m = &p.cfg.speech_mults;
        let silenced = !self.vit.alive
            || !self.vit.conscious()
            || self.asleep()
            || (self.water.in_water && self.water.head != HeadPos::Above)
            || matches!(
                self.airway,
                AirwayState::Held | AirwayState::Choking | AirwayState::None
            );
        let cs = thermal::cold_shock(
            self.water.in_water,
            self.water
                .water_c
                .map(|w| w - self.profile.pop.shift_at(Some(w))),
            self.water.immersed_s,
        );
        let inp = crate::speech::SpeechInput {
            breath: Some(exertion::breath(&self.effort, None, false, p)),
            chest_sev: sev(BodyPart::Chest),
            neck_sev: sev(BodyPart::Neck),
            head_sev: sev(BodyPart::Head),
            chest_mult: Some(mult(BodyPart::Chest, &m.chest_wound)),
            neck_mult: Some(mult(BodyPart::Neck, &m.neck)),
            head_mult: Some(mult(BodyPart::Head, &m.head)),
            shock_class: crate::bleeding::shock_class_of(self.blood.lost_l, self.blood_volume_l()),
            arousal: self.arousal.level,
            shiver: self.thermal.shiver,
            bac: self.intox.bac_g_l,
            pain: self.pain,
            speech_cap: self.caps(ctx, p).speech / Capacities::of_body(&self.phys).speech.max(1e-9),
            silenced,
            extra_mult: cs.speech_mult * mods_product(&self.mods).speech.min(1.0),
        };
        crate::speech::speech_budget(&inp, seconds, volume, p)
    }

    /// \[NEW\] Words of a species whose signal is not a voice (scent, sign, vibration ...): neither breath, chest, throat
    /// nor water at the mouth count. Who is dead, unconscious or asleep signals nothing. The rate is that of unhurried
    /// speech, slowed by what slows the mind and the body (shock, arousal, drink, pain).
    pub fn signal_budget(
        &self,
        seconds: f64,
        volume: we_contracts::scales::Volume,
        p: &BodyParams,
    ) -> we_contracts::body::SpeechBudget {
        let head_sev = self
            .wounds
            .iter()
            .filter(|w| w.part == BodyPart::Head)
            .map(|w| w.severity)
            .max()
            .unwrap_or(0);
        let inp = crate::speech::SpeechInput {
            breath: Some(we_contracts::scales::Breath::Even),
            chest_sev: 0,
            neck_sev: 0,
            head_sev,
            // Neither chest nor neck speaks here; the head eases with the healing of each wound, as in `speech_budget`.
            chest_mult: None,
            neck_mult: None,
            head_mult: Some(
                self.wounds
                    .iter()
                    .filter(|w| w.part == BodyPart::Head)
                    .map(|w| {
                        let full = crate::speech::sev_mult(&p.cfg.speech_mults.head, w.severity);
                        full + (1.0 - full) * w.healed.clamp(0.0, 1.0)
                    })
                    .fold(1.0, f64::min),
            ),
            shock_class: crate::bleeding::shock_class_of(self.blood.lost_l, self.blood_volume_l()),
            arousal: self.arousal.level,
            shiver: 0.0,
            bac: self.intox.bac_g_l,
            pain: self.pain,
            speech_cap: 1.0,
            silenced: !self.vit.alive || !self.vit.conscious() || self.asleep(),
            extra_mult: 1.0,
        };
        crate::speech::speech_budget(&inp, seconds, volume, p)
    }

    /// The body's bmi-independent skin area, m2.
    pub fn bsa_m2(&self) -> f64 {
        bsa_m2(&self.phys)
    }

    /// \[NEW\] 8.10 age the body to `new_age` (body age in human years, the age of a human of the same
    /// maturity: the caller calls it as the person ages, e.g. at the daily tick or on a birthday). The profile regrows along its
    /// percentiles (`BodyProfile::grow`) and everything built from the age follows it:
    /// * reserves: age. A child (younger than `GROWTH_END_Y` before the call) is due the growth of its curve
    ///   up to `GROWTH_END_Y` (`Reserves::due`): lean tissue, the stature that comes with it, and fat, the change of the
    ///   fat of the reference body (its mass at the Deurenberg share of its height and age). Nothing grows here: the
    ///   ledger builds it out of what the child eats beyond its need, so who starves stays small. What is not built when
    ///   it is next asked as an adult never is. From then on the mass is the ledger's alone.
    /// * total body water `tbw0_l` (Watson) and the water norm (`water_norm_for`) of the new age.
    /// * effort: VO2max of the new age, W'0 of the mass (the W' balance keeps its share).
    /// * the physical body (`phys`) of the new profile, whose mass is the ledger's mass.
    ///
    /// BMR and the food and water capacities follow, since they are computed from the reserves.
    ///
    /// All or nothing: on Err (a profile the physical body refuses) the body keeps its age and its
    /// reserves, so a caller that retries every day does not add the same growth again.
    pub fn grow_to(&mut self, new_age: f64) -> Result<(), CheckError> {
        self.sync_mass();
        let growing = self.profile.age < GROWTH_END_Y;
        // The growth ends inside this call: grow up to its end first, then age as an adult.
        let grown = self.profile.grow(if growing && new_age > GROWTH_END_Y {
            GROWTH_END_Y
        } else {
            new_age
        })?;
        let mut r = self.needs.reserves.clone();
        if growing {
            let fat_ref = |kg: f64, cm: f64, at: &BodyProfile| {
                let bmi = kg / (cm / 100.0 * cm / 100.0) / we_core::math::cbrt(at.pop.mass_k);
                kg * deurenberg_fat(bmi, at.age, at.sex)
            };
            // The curve goes on from what the child has built with what it is due already; what it has eaten itself
            // fat or gone thin by is no growth.
            let (kg, cm) = (r.kg0 + r.due.kg(), r.cm + r.due.cm);
            let to_kg = kg * (grown.kg / self.profile.kg.max(1e-9)).max(1.0);
            let to_cm = cm * (grown.cm / self.profile.cm.max(1e-9));
            let more = to_kg - kg;
            // Less fat than before is no loss: the lean tissue is built out of it.
            let fat = (fat_ref(to_kg, to_cm, &grown) - fat_ref(kg, cm, &self.profile)).min(more);
            r.due.fat_kg += fat;
            r.due.lean_kg += more - fat;
            r.due.cm = to_cm - r.cm;
        }
        if !growing {
            r.due = crate::book::Due::default();
        }
        let mut np = if grown.age < new_age {
            grown.grow(new_age)?
        } else {
            grown
        };
        r.age = np.age;
        np.cm = r.cm;
        r.tbw0_l = r.tbw_of();
        if !r.kleiber {
            r.water_norm_ml_day = r.norm_of();
        }
        if r.kg > 0.0 {
            np.kg = r.kg;
            np.fat_frac = (r.fat_kg / r.kg).clamp(0.03, 0.6);
        }
        let phys = np.phys()?;
        let fresh = exertion::fresh_effort(np.age, np.sex, np.fitness, np.kg);
        let share = self.effort.frac();
        self.effort.vo2max = fresh.vo2max;
        self.effort.w0_j = fresh.w0_j;
        self.effort.w_bal_j = fresh.w0_j * share;
        self.effort.mass_kg = fresh.mass_kg;
        self.needs.reserves = r;
        self.phys = phys;
        self.profile = np;
        Ok(())
    }

    /// \[NEW\] The physical body follows the energy ledger (integration v2, T1): the mass of the
    /// profile, of the checks body (`phys`) and of the effort state is the reserves' mass, and the
    /// profile's fat share is the reserves' (clamped to the profile range 0.03..=0.6). Called at the
    /// end of every step and by `grow_to`; a no-op while the mass is unchanged.
    pub fn sync_mass(&mut self) {
        let r = &self.needs.reserves;
        let kg = r.kg;
        if !(kg.is_finite() && kg > 0.0) {
            return;
        }
        if kg != self.profile.kg || kg != self.phys.mass_kg || kg != self.effort.mass_kg {
            if self.effort.mass_kg > 0.0 {
                let k = kg / self.effort.mass_kg;
                self.effort.w0_j *= k;
                self.effort.w_bal_j *= k;
            }
            self.effort.mass_kg = kg;
            self.phys.mass_kg = kg;
            self.profile.kg = kg;
        }
        self.profile.fat_frac = (r.fat_kg / kg).clamp(0.03, 0.6);
        // The stature has grown with the tissue.
        if r.cm != self.profile.cm {
            self.profile.cm = r.cm;
            self.phys.height_m = r.cm / 100.0;
        }
    }

    /// \[NEW\] What this body needs besides rest, effort and warmth over the next minutes, kcal per Earth day: growth, a
    /// child in the womb, milk. The third argument of `Reserves::spend_kcal` for who lays its table.
    pub fn besides_kcal_day(&self, minutes: f64) -> f64 {
        let day_min = crate::needs::EARTH_DAY_MIN;
        self.extra_kcal_day + self.needs.reserves.builds_kcal_day(minutes, day_min)
    }

    /// \[NEW\] The heat this body makes at rest and by an effort, W/m2 of its skin: what its ledger pays.
    pub fn heat_w_m2(&self, met: f64) -> f64 {
        let w = self.needs.reserves.heat_kcal_min(met) * crate::book::KCAL_J / 60.0;
        w / bsa_m2(&self.phys).max(1e-9)
    }

    /// \[NEW\] What this body has against the cold (`Reserves::shell`).
    pub fn shell(&self) -> we_checks::cold::Shell {
        let coat = self.profile.pop.coat_clo;
        self.needs.reserves.shell(bsa_m2(&self.phys), coat)
    }

    /// \[NEW\] Energy a calm step of `minutes` world minutes with `act` spends, kcal: the reserves'
    /// `spend_kcal` at the MET the body takes for the step (`act.met`, 1 asleep or unconscious, the
    /// swim MET in deep water) plus the life subsystem's extra demand. A ration of this much plus
    /// `Reserves::owed_kcal` keeps the body's mass (integration v2, T1). A step cut into chemistry or
    /// acute pieces re-reads the MET per piece, so this is exact for one calm piece only.
    pub fn spend_kcal(&self, minutes: f64, act: &BodyAction) -> f64 {
        self.needs
            .reserves
            .spend_kcal(minutes, self.step_met(act), self.extra_kcal_day)
    }

    /// Maximal force of a hand at these capacities, N (s06 3.5). The strength holds the effort and the
    /// cold hands already, so both factors are 1 (each counts once, DECISIONS 59).
    pub(super) fn force_of(&self, caps: &Capacities) -> f64 {
        exertion::max_force_n(caps.strength, self.profile.kg, 1.0, None)
    }

    /// \[NEW\] What he pulls and holds with, as he is now, N.
    pub fn force_n(&self, ctx: &StepCtx, p: &BodyParams) -> f64 {
        self.force_of(&self.caps(ctx, p))
    }

    /// \[NEW\] [right, left]: the hand can hold and work. An arm wound of severity 5, a tourniquet or a lost limb takes it
    /// away.
    pub fn hands_work(&self) -> [bool; 2] {
        [BodyPart::RightArm, BodyPart::LeftArm]
            .map(|a| !self.lost_parts.contains(&a) && crate::injury::arm_works(&self.wounds, a))
    }

    /// \[NEW\] Takes a posture by his own will. False: unconscious, in water, or an infant who would stand: nothing
    /// changed.
    pub fn take_posture(&mut self, to: Posture) -> bool {
        let infant = to == Posture::Stand && !crate::locomotion::stands_at(self.profile.age);
        if !self.vit.conscious() || self.water.in_water || infant {
            return false;
        }
        self.posture = to;
        if !to.is_lying() {
            self.legs_till_s = self.t_s;
        }
        true
    }

    /// \[NEW\] Thrown down or fainted: he lies, unless the water holds him.
    pub fn lie_down_forced(&mut self) {
        if !self.water.in_water {
            self.posture = Posture::LieDown;
        }
    }

    /// \[NEW\] What the body can take into its hands and carry now under gravity 'g', m/s2 (s09 3.18 hold check),
    /// from the same maximal force as `timing_view`. The hands are those of `hands_work`. Who is unconscious or dead has no usable hand and no
    /// strength.
    pub fn hold_limits(
        &self,
        g: f64,
        ctx: &StepCtx,
        p: &BodyParams,
    ) -> crate::locomotion::HoldLimits {
        let force = self.force_of(&self.caps(ctx, p));
        // What each arm bears: the strength holds the mean over both.
        let mut arms = crate::injury::part_factors(&self.wounds);
        for o in &self.profile.old_wounds {
            arms[o.part as usize] *= crate::profile::old_wound_factor(o.severity);
        }
        for part in &self.lost_parts {
            arms[*part as usize] = 0.0;
        }
        let arms = [BodyPart::RightArm, BodyPart::LeftArm].map(|a| arms[a as usize]);
        let mean = (arms[0] + arms[1]) / 2.0;
        let works: Vec<f64> = if self.vit.conscious() {
            (self.hands_work().into_iter().zip(arms))
                .filter_map(|(w, f)| w.then_some(f))
                .collect()
        } else {
            Vec::new()
        };
        let hand = if works.is_empty() || !(mean > 0.0) {
            0.0
        } else {
            force / mean * works.iter().sum::<f64>() / works.len() as f64
        };
        crate::locomotion::HoldLimits::of(force, hand, works.len() as u8, g, p)
    }

    /// \[NEW\] Timing view of the body now (s06 3.23): mover view with `load_kg`, walk speed on the
    /// ground, slope, water and light of `env`, sprint speed, rise time, fine hands (the fine motor
    /// capacity: age, arm wounds, cold, arousal, alcohol), maximal force and `reaction_ms` as the
    /// caller measured it. Ready for `timing::action_seconds`, `timing::item_seconds` and for a
    /// per-body timing port (requests/we-acts-social.md 6).
    ///
    /// `load_kg` is the whole load the body carries (it becomes `MoverView::load_frac`);
    /// `env.load_kg` is extra and `speed_ms` adds it on top, so a load belongs in one of the two,
    /// never in both. Only `walk_ms` reads `env`: `sprint_ms` is the sprint speed with the effort left
    /// and nothing of the ground (the vmax of a dash in s06 3.23) and `rise_s` knows only `load_kg`. The view does
    /// not know its planet: `TimingView::with_g` tells it.
    pub fn timing_view(
        &self,
        load_kg: f64,
        env: &crate::locomotion::MoveEnv,
        reaction_ms: f64,
        ctx: &StepCtx,
        p: &BodyParams,
    ) -> crate::timing::TimingView {
        let mover = self.mover_view(load_kg, ctx, p);
        let caps = self.caps(ctx, p);
        crate::timing::TimingView {
            walk_ms: crate::locomotion::speed_ms(&mover, crate::locomotion::Gait::Walk, env, p),
            sprint_ms: crate::locomotion::sprint_ms(&mover) * mover.effort_speed,
            rise_s: crate::locomotion::rise_seconds(mover.speed_cap, mover.load_frac, p),
            fine_hands: caps.fine,
            max_force_n: self.force_of(&caps),
            reaction_ms,
            g_ms2: None,
            mover,
        }
    }
}

/// strike (s06 3.29): attack -> resolve_damage of the kernel; wounds completed to the body schema, the
/// striker's hand bruise applied to the attacker. Melee: the defender's dodge/parry is rolled here with
/// 'defense_dis' and compared by opposed(); missiles: defence disadvantage becomes attacker advantage.
#[allow(clippy::too_many_arguments)]
pub fn strike(
    attacker: &mut Body,
    defender: &mut Body,
    weapon: &we_checks::combat::Weapon,
    opts: &we_checks::combat::AttackOpts,
    defense_dis: u32,
    ctx: &StepCtx,
    p: &BodyParams,
    key: &RollKey,
    out_att: &mut Vec<BodyEvent>,
    out_def: &mut Vec<BodyEvent>,
) -> Result<StrikeResult, CheckError> {
    let judge = Judge::standard();
    let src = DiceSource::new(defender.seed, DiceScope::Fight);
    let att = attacker.actor_sheet(ctx, p);
    let def = defender.actor_sheet(ctx, p);
    let mut o = opts.clone();
    // s06 3.29 (d): in melee the defender's dodge/parry rolls with the disadvantage (the kernel's
    // AttackOpts.defense_disadvantage, so the sealed record holds the defence); missiles: each level
    // becomes one level of attacker advantage (owner defense_dis_ranged_as_advantage = 1).
    if weapon.is_ranged() {
        o.advantage = o.advantage.saturating_add(defense_dis);
    } else {
        o.defense_disadvantage = o.defense_disadvantage.saturating_add(defense_dis);
    }
    let rec = judge.attack(&att, &def, weapon, &src, key, &o)?;
    let hit = rec.hit();
    let at = defender.t_s;
    if !hit {
        Sink {
            epoch: defender.epoch,
            out: out_def,
        }
        .push(BodyEventKind::Miss, Some(Cause::Fight), at);
        return Ok(StrikeResult {
            hit: false,
            part: rec.part(),
            wound: None,
            striker_wound: None,
        });
    }
    let dmg = judge.resolve_damage(&rec, &att, &def, weapon, &src, None)?;
    Sink {
        epoch: defender.epoch,
        out: out_def,
    }
    .push(BodyEventKind::Hit, Some(Cause::Fight), at);
    let wound = dmg.wound().map(|w| {
        defender.add_check_wound(w, out_def);
        w.id
    });
    let striker_wound = dmg.striker_wound().map(|w| {
        attacker.add_check_wound(w, out_att);
        w.id
    });
    let legs_out = defender
        .wounds
        .iter()
        .any(|w| matches!(w.part, BodyPart::LeftLeg | BodyPart::RightLeg) && w.severity >= 4);
    if legs_out && !defender.posture.is_lying() && !defender.water.in_water {
        defender.posture = Posture::LieDown;
        Sink {
            epoch: defender.epoch,
            out: out_def,
        }
        .push(BodyEventKind::Prone, Some(Cause::Fight), at);
    }
    Ok(StrikeResult {
        hit: true,
        part: rec.part(),
        wound,
        striker_wound,
    })
}

impl Body {
    /// threat (s06 3.17-3.18): intensity from facts; with dice a fear save sets the fear state.
    pub fn threat(
        &mut self,
        kind: &crate::arousal::ThreatKind<'_>,
        roll: bool,
        ctx: &StepCtx,
        p: &BodyParams,
    ) -> (f64, Option<FearState>) {
        let i = crate::arousal::threat_level(kind, &self.phys, self.blood_volume_l(), p);
        if !roll || i <= 0.0 || !self.vit.conscious() {
            return (i, None);
        }
        let sheet = self.actor_sheet(ctx, p);
        let key = self.key().sub(("fear", self.ms_key(), (i * 10.0) as i64));
        let st = match Judge::standard()
            .save_fear(&sheet, i, &self.dice(), &key)
            .map(|r| r.effect)
        {
            Ok(we_checks::saves::SaveEffect::Panic) => FearState::Panic,
            Ok(we_checks::saves::SaveEffect::Shaken) => FearState::Shaken,
            _ => FearState::Steady,
        };
        self.fear(st, p);
        (i, Some(st))
    }

    /// Frostbite from a wind chill exposure on parts.
    pub fn frostbite(
        &mut self,
        air_c: f64,
        wind_kmh: f64,
        minutes: f64,
        parts: &[BodyPart],
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
    ) {
        let g = p.cfg.frost_grades;
        let ws = crate::injury::frostbite(
            air_c,
            wind_kmh,
            minutes,
            parts,
            g,
            &self.key().sub(("frost", self.ms_key())),
            self.now(),
        );
        for w in ws {
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(
                BodyEventKind::Frostbite { part: w.part },
                Some(Cause::Frost),
                self.t_s,
            );
            self.add_wound(w, out);
        }
    }

    // ----- commands -----

    /// Eat food (kcal, water in it).
    pub fn eat(&mut self, kcal: f64, water_ml: f64) {
        self.needs.reserves.eat(kcal, water_ml);
    }
    /// \[NEW\] `eat` of a meal whose dry matter is known.
    pub fn eat_meal(&mut self, m: crate::book::Meal) {
        self.needs.reserves.eat_meal(m);
    }

    /// `drink_on` in a day of 24 h (`StepCtx::default`), with dice of this very moment for dirty water.
    pub fn drink(&mut self, ml: f64, sea: bool, dirty: bool, p: &BodyParams) -> Option<IllnessId> {
        let foul = dirty.then(|| self.ms_key());
        self.drink_on(ml, sea, foul, StepCtx::default().day_min, p)
    }

    /// Drink water. 'foul_day' = the day on which this water is foul (None = clean): `expose_water` of that day.
    /// 'day_min' = minutes in a day of the planet.
    pub fn drink_on(
        &mut self,
        ml: f64,
        sea: bool,
        foul_day: Option<i64>,
        day_min: f64,
        p: &BodyParams,
    ) -> Option<IllnessId> {
        self.needs.reserves.drink(ml, sea);
        foul_day.and_then(|d| self.expose_water(d, day_min, p))
    }

    /// \[NEW\] A well that is foul on this day may carry a waterborne illness (rolled with the body's dice). All drinks of one
    /// day are one roll.
    pub fn expose_water(&mut self, day: i64, day_min: f64, p: &BodyParams) -> Option<IllnessId> {
        let dice = self.dice();
        let key = self.key().sub(("dirty", day));
        let waterborne: Vec<(IllnessId, f64)> = p
            .illnesses
            .iter()
            .filter(|(_, s)| s.waterborne)
            .map(|(k, s)| (*k, crate::contagion::hazard(s, 1.0, 1.0)))
            .collect();
        waterborne
            .into_iter()
            .find(|&(id, met)| self.catch(id, met, day_min, p, &dice, &key))
            .map(|(id, _)| id)
    }

    /// Alcohol: grams of ethanol. Whether the stomach is fed is read from the body's own gut energy
    /// (`gut_kcal` above `FED_GUT_KCAL_MIN`) after its catch-up, so live and scene drinks share one rule.
    pub fn alcohol(&mut self, g: f64, _fed: bool) {
        let m = self.now_min();
        let fed = self.needs.reserves.gut_kcal > crate::intox::FED_GUT_KCAL_MIN;
        self.intox.drink(g, fed, m);
    }

    /// Take a substance dose.
    pub fn dose(&mut self, substance: &str, mg: f64) {
        let t = self.now_min();
        self.pharma.doses.push(Dose {
            substance: substance.to_string(),
            mg,
            t_min: t,
        });
    }

    /// An antidote blocks a substance by a share.
    pub fn antidote(&mut self, substance: &str, block: f64) {
        let e = self
            .pharma
            .antidotes
            .entry(substance.to_string())
            .or_insert(0.0);
        *e = e.max(block.clamp(0.0, 1.0));
    }

    /// \[NEW\] Nobody sleeps on his feet: who falls asleep lies, on his back unless he lay already.
    pub(crate) fn lie_down_to_sleep(&mut self) {
        if !self.posture.is_lying() && !self.water.in_water {
            self.posture = Posture::LieUp;
        }
    }

    /// Fall asleep for 'minutes' (None = what his age needs, `sleep_need_min`).
    pub fn fall_asleep(
        &mut self,
        minutes: Option<f64>,
        quality: Option<f64>,
        ctx: &StepCtx,
        out: &mut Vec<BodyEvent>,
    ) {
        if !self.vit.conscious() || self.asleep() {
            return;
        }
        let m = minutes.unwrap_or(crate::sleep::sleep_need_min(self.profile.age, ctx.day_min));
        self.needs.sleep = self.needs.sleep.apply_sleep(self.now_min(), m, quality);
        self.lie_down_to_sleep();
        self.asleep_told = true;
        Sink {
            epoch: self.epoch,
            out,
        }
        .push(BodyEventKind::FellAsleep, None, self.t_s);
    }

    /// Wake now (forced).
    pub fn wake(&mut self, cause: Cause, ctx: &StepCtx, p: &BodyParams, out: &mut Vec<BodyEvent>) {
        if !self.asleep() {
            return;
        }
        let now = self.now_min();
        let stage = sleep_stage(now - self.needs.sleep.since);
        let lvl = self.needs_view(ctx, p).sleep_level;
        self.needs.sleep = self.needs.sleep.wake_at(now);
        let total = inertia_min(stage, lvl, p);
        self.woke = Some(Woke {
            stage,
            total_min: total,
            left_min: total,
        });
        self.asleep_told = false;
        Sink {
            epoch: self.epoch,
            out,
        }
        .push(BodyEventKind::Woke, Some(cause), self.t_s);
    }

    /// A sound reaches a sleeper: rolls the wake chance; true when woken.
    pub fn hear_sound(
        &mut self,
        db: f64,
        meaningful: bool,
        ambient_db: Option<f64>,
        ctx: &StepCtx,
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
    ) -> bool {
        if !self.asleep() || !self.vit.conscious() {
            return false;
        }
        let stage = sleep_stage(self.now_min() - self.needs.sleep.since);
        let lvl = self.needs_view(ctx, p).sleep_level;
        let th = wake_threshold_db(
            stage,
            self.profile.age,
            lvl,
            self.intox.bac_g_l,
            meaningful,
            p,
        );
        let pw = wake_chance(db, th, ambient_db, p);
        let roll = self.dice().roll(
            &self.key().sub(("sound", self.ms_key(), (db * 10.0) as i64)),
            10_000,
        );
        if f64::from(roll) <= (pw * 10_000.0).round() {
            self.wake(Cause::Sound, ctx, p, out);
            true
        } else {
            false
        }
    }

    /// Add a wound (combat, falls, burns...).
    pub fn add_wound(&mut self, w: Wound, out: &mut Vec<BodyEvent>) {
        let at = self.t_s;
        let mut sink = Sink {
            epoch: self.epoch,
            out,
        };
        if w.severity >= 5 && matches!(w.part, BodyPart::Head | BodyPart::Neck | BodyPart::Chest) {
            self.vit.die(DeathCause::Wound, &mut sink, at);
        }
        // The rule of the damage (we-checks `apply_damage`): a severe wound of a leg or the head throws him down.
        if w.severity >= 3
            && matches!(
                w.part,
                BodyPart::Head | BodyPart::LeftLeg | BodyPart::RightLeg
            )
        {
            self.lie_down_forced();
        }
        // A wound that grows worse destroys what it had not destroyed yet.
        let known = self.wounds.iter().find(|x| x.id == w.id);
        if known.is_none_or(|x| x.severity < w.severity) && w.healed < 1.0 {
            let open = known.map(|x| (x.severity, x.healed));
            self.needs.reserves.hurt(w.severity, open.into_iter());
        }
        self.wounds.retain(|x| x.id != w.id);
        self.wounds.push(w);
    }

    /// A we-checks wound record (from resolve_damage).
    pub fn add_check_wound(&mut self, w: &we_checks::actor::Wound, out: &mut Vec<BodyEvent>) {
        let now = self.now();
        self.add_wound(Wound::from_check(w, now), out);
    }
}
