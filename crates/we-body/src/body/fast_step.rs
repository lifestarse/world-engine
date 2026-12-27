use super::*;

impl Body {
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn fast_step(
        &mut self,
        h: f64,
        at0: f64,
        met: f64,
        env: &we_contracts::body::BodyEnv,
        act: &BodyAction,
        ctx: &StepCtx,
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
        sweat_ml: &mut f64,
        insensible: &mut Option<f64>,
    ) {
        let at1 = at0 + h;
        // effort
        exertion::step_effort(&mut self.effort, met, h);
        // hold
        if let Some(force) = act
            .hold_force_n
            .filter(|_| self.holding || self.vit.conscious())
        {
            self.holding = true;
            let caps = self.caps(ctx, p);
            let max_n = self.force_of(&caps);
            let frac = exertion::frac_needed(force, max_n);
            let hf =
                thermal::hand_function(self.thermal.hand_exposure, self.thermal.shiver).max(0.05);
            let out_ = if self.vit.conscious() {
                exertion::step_hold(&mut self.grip, frac, h, &[1.0 / hf], p)
            } else {
                // s06 3.5: unconscious with a hold need -> grip.left = 0, ReleasedGrip(unconscious)
                self.grip.left = 0.0;
                HoldOutcome::Released
            };
            if out_ == HoldOutcome::Released {
                self.holding = false;
                Sink {
                    epoch: self.epoch,
                    out,
                }
                .push(
                    BodyEventKind::ReleasedGrip,
                    Some(if self.vit.conscious() {
                        Cause::Hands
                    } else {
                        Cause::Unconscious
                    }),
                    at1,
                );
            }
        } else {
            if self.holding {
                self.holding = false;
            }
            exertion::step_hold(&mut self.grip, 0.0, h, &[], p);
        }
        // thermal
        let in_water = self.water.in_water;
        let bm = bac_mods(self.intox.bac_g_l);
        let fever = fever_c(&self.wounds, p) + self.illness_fever(ctx, p);
        let inp = ThermalIn {
            in_water,
            air_c: env.air_c,
            water_c: env.water_c,
            wind: env.wind_m_s.unwrap_or(0.0),
            rh: env.rh,
            heat_w_m2: if in_water {
                0.0
            } else {
                env.heat_w_m2.unwrap_or(0.0)
            },
            met,
            extra_heat_w: act.extra_heat_w,
            t_set: 37.0 + fever,
            heat_loss: bm.heat_loss,
            endurance: full_caps(
                &self.phys,
                &self.wounds,
                &self.profile.old_wounds,
                self.blood.lost_l,
                &self.state_mult_x(ctx, p, false, &exertion::effort_mods(self.effort.frac(), p)),
            )
            .endurance,
        };
        let th = step_thermal(
            &mut self.thermal,
            &mut self.clothing,
            &self.phys,
            h,
            &inp,
            p,
        );
        if th.gap_air {
            self.gaps.insert(if in_water {
                DataGap::WaterTemp
            } else {
                DataGap::AirTemp
            });
        }
        if th.gap_rh {
            self.gaps.insert(DataGap::Humidity);
        }
        *sweat_ml += th.sweat_ml;
        if let Some(i) = th.insensible_ml {
            *insensible = Some(insensible.unwrap_or(0.0) + i);
        }
        for (sig, t) in th.signals {
            self.on_thermal(sig, at0 + t, p, out);
        }
        // water
        if self.water.in_water {
            self.water.carry_s += h;
            let dice = self.dice();
            let key = self.key();
            let wi = WaterIn {
                posture: self.posture,
                depth_m: env.depth_m,
                wave_m: env.wave_m.unwrap_or(0.0),
                flow_ms: env.flow_ms.unwrap_or(0.0),
                cm: self.profile.cm,
                skill: self.profile.swim,
                buoyant: self.buoyant(env.water_density.unwrap_or(1000.0), p),
                met,
                trained: self.profile.apnea_trained,
                hand_exposure: self.thermal.hand_exposure,
                w_frac: self.effort.frac(),
                water_c: env.water_c,
                blood_down: self.blood.keeps_down(self.blood_volume_l()),
            };
            let mut k: f64 = 0.0;
            while self.water.carry_s >= 1.0 - 1e-9 {
                self.water.carry_s -= 1.0;
                k += 1.0;
                let mut sink = Sink {
                    epoch: self.epoch,
                    out,
                };
                self.water
                    .tick(&mut self.vit, &wi, &dice, &key, at0 + k.min(h), &mut sink);
            }
            self.airway = self.water.airway;
        }
        // bleeding (wounds outside the schema do not bleed, w1 3.15 c)
        let v = self.blood_volume_l();
        let valid = self.valid_wounds_first();
        {
            let mut sink = Sink {
                epoch: self.epoch,
                out,
            };
            self.blood.step(
                &mut self.wounds[..valid],
                v,
                h,
                &self.press,
                &mut self.vit,
                at0,
                &mut sink,
            );
        }
        let blood_down = self.blood.keeps_down(v);
        // compression
        {
            let mut sink = Sink {
                epoch: self.epoch,
                out,
            };
            if let Some(a) = self
                .asph
                .step(&mut self.vit, h, at0, blood_down, p, &mut sink)
            {
                if !self.water.in_water {
                    self.airway = a;
                }
            }
        }
        // arousal
        self.arousal.step(act.threat, h, at1, p);
        // s06 3.26 step 6: on land, alive, unconscious: unconscious_s += dt (every cause)
        if !self.water.in_water && self.vit.alive && self.vit.unconscious() {
            self.vit.unconscious_s += h;
        }
        // waking from shock after shock_wake_s with the class back below 3 and status not Unconscious/Dead
        if self.vit.loc_cause == Some(LocCause::Shock)
            && crate::bleeding::shock_class_of(self.blood.lost_l, v) < 3
            && !blood_down
            && self.vit.unconscious_s >= p.shock_wake_s
        {
            self.vit.wake(
                Cause::Rested,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
                at1,
            );
        }
        // waking from blood loss when below the faint threshold again (transfusion/restoration)
        if self.vit.loc_cause == Some(LocCause::BloodLoss) && self.vit.alive && !blood_down {
            self.vit.wake(
                Cause::Rested,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
                at1,
            );
        }
        // heat/cold faints lift when the core is back in range
        let core = self.thermal.core_c;
        // s06 3.26 step 6: Hypothermia wakes at core >= 28, Heatstroke below 39; never while the blood loss keeps it down
        if self.vit.alive
            && !blood_down
            && ((self.vit.loc_cause == Some(LocCause::Hypothermia)
                && core >= thermal::UNCONSCIOUS_C)
                || (self.vit.loc_cause == Some(LocCause::Heatstroke) && core < 39.0))
        {
            self.vit.wake(
                Cause::Rested,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
                at1,
            );
        }
        if !self.vit.conscious() && !self.water.in_water && !self.posture.is_lying() {
            self.posture = Posture::LieDown;
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(BodyEventKind::Prone, Some(Cause::Unconscious), at1);
        }
    }

    pub(in super::super) fn illness_fever(&self, ctx: &StepCtx, p: &BodyParams) -> f64 {
        let t = self.now_min();
        self.illnesses
            .iter()
            .filter(|i| {
                p.illnesses
                    .get(&i.id)
                    .is_some_and(|s| i.stage(s, t, ctx.day_min) == Stage::Sick)
            })
            .map(|i| ill_fever(i.severe))
            .fold(0.0, f64::max)
    }

    pub(in super::super) fn on_thermal(
        &mut self,
        sig: ThermalSignal,
        at: f64,
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
    ) {
        let mut sink = Sink {
            epoch: self.epoch,
            out,
        };
        match sig {
            ThermalSignal::Hypothermia => {
                sink.push(BodyEventKind::Hypothermia, Some(Cause::Hypothermia), at)
            }
            ThermalSignal::FaintCold => self.vit.faint(LocCause::Hypothermia, &mut sink, at),
            ThermalSignal::DeathCold => self.vit.die(DeathCause::Hypothermia, &mut sink, at),
            ThermalSignal::HeatExhaustion => {
                sink.push(BodyEventKind::HeatExhaustion, Some(Cause::Heatstroke), at);
                let (a, b) = p.heat_exhaustion_mults;
                let mut m = caps_one();
                // s06 8.4: endurance 0.8, cognition 0.95
                m.endurance = a;
                m.cognition = b;
                self.mods.retain(|x| x.name != ModName::HeatExhaustion);
                self.mods.push(Mod {
                    name: ModName::HeatExhaustion,
                    until_s: Some(at + 3600.0),
                    mult: m,
                    cough: false,
                });
            }
            ThermalSignal::Heatstroke => {
                sink.push(BodyEventKind::Heatstroke, Some(Cause::Heatstroke), at);
                self.vit.faint(LocCause::Heatstroke, &mut sink, at);
            }
            ThermalSignal::DeathHeat => self.vit.die(DeathCause::Heatstroke, &mut sink, at),
            ThermalSignal::HandsNumb => {
                sink.push(BodyEventKind::HandsNumb, Some(Cause::Hypothermia), at)
            }
            ThermalSignal::Frostbite(part, sev) => {
                sink.push(BodyEventKind::Frostbite { part }, Some(Cause::Frost), at);
                let since = sink.instant(at);
                let id = WoundId::derived(("frost", self.id, part, sev));
                self.wounds
                    .retain(|w| !(w.part == part && w.kind == WoundKind::Frost));
                self.wounds
                    .push(Wound::new(id, part, WoundKind::Frost, sev, 0.0, since));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn slow_step(
        &mut self,
        minutes: f64,
        start_min: f64,
        met: f64,
        sweat_ml: f64,
        insensible: Option<f64>,
        act: &BodyAction,
        ctx: &StepCtx,
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
    ) {
        let now_min = start_min + minutes;
        let at = self.t_s;
        let dice = self.dice();
        let key = self.key();
        let judge = Judge::standard();
        // alcohol
        let r = widmark_r(self.profile.sex);
        self.intox.step(minutes, now_min, r, self.profile.kg);
        if let Some((dose_mg, ep, n)) = self.intox.lethal_roll_due(r, self.profile.kg) {
            let sheet = self.actor_sheet(ctx, p);
            if let Ok(res) = judge.save_poison(
                &sheet,
                dose_mg,
                1.0,
                &dice,
                &key.sub(("alcohol", (ep * 60_000.0) as i64, n)),
            ) {
                if res.effect == we_checks::saves::SaveEffect::Lethal {
                    self.vit.die(
                        DeathCause::Alcohol,
                        &mut Sink {
                            epoch: self.epoch,
                            out,
                        },
                        at,
                    );
                }
            }
        }
        if self.intox.bac_g_l >= UNCONSCIOUS_BAC && self.vit.conscious() {
            self.vit.faint(
                LocCause::Alcohol,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
                at,
            );
        } else if self.vit.loc_cause == Some(LocCause::Alcohol)
            && self.intox.bac_g_l < BAC_WAKE
            && self.vit.alive
            && !self.blood.keeps_down(self.blood_volume_l())
        {
            self.vit.wake(
                Cause::Rested,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
                at,
            );
        }
        if bac_mods(self.intox.bac_g_l).vomit && !self.intox.vomit_told {
            self.intox.vomit_told = true;
            self.vomit_pending += 1;
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(BodyEventKind::Vomit, Some(Cause::Alcohol), at);
        }
        // substances
        if let Some(table) = p.cfg.substances.as_ref() {
            self.pharma_step(table, now_min, at, ctx, p, &judge, &dice, &key, out);
        }
        // needs ledger
        let losses = StepLosses {
            met,
            sweat_ml,
            vomit: std::mem::take(&mut self.vomit_pending),
            diarrhea: std::mem::take(&mut self.diarrhea_pending),
            diuresis_ml: self.intox.take_diuresis_ml(),
            insensible_ml: insensible,
            extra_kcal_day: self.extra_kcal_day,
        };
        let (evs, death) = self.needs.reserves.step(minutes, &losses, ctx.day_min, p);
        {
            let mut sink = Sink {
                epoch: self.epoch,
                out,
            };
            for e in evs {
                sink.push(e, None, at);
            }
            if let Some(d) = death {
                self.vit.die(d, &mut sink, at);
            }
        }
        // blood restoration while nothing bleeds
        if !self.wounds.iter().any(crate::bleeding::bleeding_active) {
            let v = self.blood_volume_l();
            self.blood.restore(minutes, ctx.day_min, v);
        }
        // healing
        let nutrition = if self.needs.reserves.store_kcal >= 0.0 {
            1.0
        } else {
            0.5
        };
        {
            let ep = epoch_min(self.epoch);
            let hc = HealCtx {
                dice: &dice,
                key: key.sub("heal"),
                day_min: ctx.day_min,
                nutrition,
                params: p,
            };
            let mut sink = Sink {
                epoch: self.epoch,
                out,
            };
            // w1 3.15 c: wounds outside the schema neither heal nor bleed; they stay after the valid ones
            let valid = self.valid_wounds_first();
            let unfit = self.wounds.split_off(valid);
            step_healing(
                &mut self.wounds,
                start_min,
                minutes,
                &hc,
                &mut self.vit,
                &|m| (m - ep) * 60.0,
                &mut sink,
            );
            self.wounds.extend(unfit);
        }
        let ids: Vec<WoundId> = self.wounds.iter().map(|w| w.id).collect();
        self.press.retain(|k, _| ids.contains(k));
        // illness
        self.illness_step(start_min, now_min, ctx, p, &dice, &key, out);
        // sleep
        self.sleep_step(minutes, now_min, act, ctx, p, &dice, &key, out);
        // after-drowning, heat exhaustion and other mods expire
        let t = self.t_s;
        self.mods.retain(|m| m.until_s.is_none_or(|u| u > t));
        if let Some(w) = self.woke.as_mut() {
            w.left_min = (w.left_min - minutes).max(0.0);
        }
        // pain
        let nv = self.needs_view(ctx, p);
        // Thirst hurts as it is felt (s06 3.26 "thirst levels from needs": the felt level, the one an
        // observation reports): water drunk and still in the gut already quenches it.
        let st = PainStates {
            cold_hands: self.thermal.hand_exposure,
            hangover: self.intox.hangover(now_min),
            hunger_level: nv.food_level,
            thirst_level: nv.felt_water_level,
            heat: self.thermal.heat_pain,
        };
        let analgesia = 1.0
            - (1.0 - bac_mods(self.intox.bac_g_l).analgesia)
                * (1.0 - self.pharma.effects.analgesia);
        self.pain = pain_level(&self.wounds, &st, analgesia, self.arousal.level);
        // the physical body follows the energy ledger's mass
        self.sync_mass();
        // s06 3.26 step 7: an alcohol/substance faint on land lies the body down
        if !self.vit.conscious() && !self.water.in_water && !self.posture.is_lying() {
            self.posture = Posture::LieDown;
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(BodyEventKind::Prone, Some(Cause::Unconscious), at);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn pharma_step(
        &mut self,
        table: &SubstanceTable,
        now_min: f64,
        at: f64,
        ctx: &StepCtx,
        p: &BodyParams,
        judge: &Judge,
        dice: &DiceSource,
        key: &RollKey,
        out: &mut Vec<BodyEvent>,
    ) {
        if !self
            .pharma
            .update(table, self.profile.kg, now_min)
            .is_empty()
        {
            self.gaps.insert(DataGap::Substance);
        }
        for (s, dose, ld50, ep) in self.pharma.lethal_due(table, now_min) {
            let sheet = self.actor_sheet(ctx, p);
            if let Ok(res) = judge.save_poison(
                &sheet,
                dose,
                ld50,
                dice,
                &key.sub((
                    "poison",
                    s.as_str(),
                    (ep * 60_000.0) as i64,
                    (dose * 1000.0) as i64,
                )),
            ) {
                if res.effect == we_checks::saves::SaveEffect::Lethal {
                    self.vit.die(
                        DeathCause::Poison,
                        &mut Sink {
                            epoch: self.epoch,
                            out,
                        },
                        at,
                    );
                }
            }
        }
        let e = self.pharma.effects.clone();
        let th = p.cfg.substance_event_at;
        for s in self.pharma.substances() {
            let told = self.pharma.told.entry(s).or_insert((false, false));
            if e.vomit >= th && !told.0 {
                told.0 = true;
                self.vomit_pending += 1;
                Sink {
                    epoch: self.epoch,
                    out,
                }
                .push(BodyEventKind::Vomit, Some(Cause::Substance), at);
            }
            if e.seizure >= th && !told.1 {
                told.1 = true;
                let mut sink = Sink {
                    epoch: self.epoch,
                    out,
                };
                sink.push(BodyEventKind::Seizure, Some(Cause::Substance), at);
                self.vit.faint(LocCause::Substance, &mut sink, at);
            }
        }
        if e.drowsy >= DROWSY_OUT && self.vit.conscious() {
            self.vit.faint(
                LocCause::Substance,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
                at,
            );
        } else if self.vit.loc_cause == Some(LocCause::Substance)
            && e.drowsy < 0.5
            && e.seizure < th
            && self.vit.alive
            && !self.blood.keeps_down(self.blood_volume_l())
        {
            self.vit.wake(
                Cause::Rested,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
                at,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn illness_step(
        &mut self,
        start_min: f64,
        now_min: f64,
        ctx: &StepCtx,
        p: &BodyParams,
        dice: &DiceSource,
        key: &RollKey,
        out: &mut Vec<BodyEvent>,
    ) {
        let ep = epoch_min(self.epoch);
        let mut over = Vec::new();
        for i in &self.illnesses {
            let Some(spec) = p.illnesses.get(&i.id) else {
                continue;
            };
            let d0 = i.days_passed(start_min, ctx.day_min);
            let d1 = i.days_passed(now_min, ctx.day_min);
            for d in (d0 + 1)..=d1 {
                let day_min = i.since + d as f64 * ctx.day_min;
                let at = (day_min - ep) * 60.0;
                let st = i.stage(spec, day_min, ctx.day_min);
                if st == Stage::Sick {
                    self.diarrhea_pending += spec.diarrhea_per_day;
                    if i.severe {
                        let pd = daily_p_roll(crate::illness::daily_death_p(spec, i.days));
                        if pd > 0 && dice.roll(&key.sub(("ill", i.id, d)), 10_000) <= pd {
                            self.vit.die(
                                DeathCause::Illness(i.id),
                                &mut Sink {
                                    epoch: self.epoch,
                                    out,
                                },
                                at,
                            );
                        }
                    }
                }
            }
            if i.stage(spec, now_min, ctx.day_min) == Stage::Over {
                let at = (i.over_at(spec, ctx.day_min) - ep) * 60.0;
                over.push((
                    i.id,
                    at,
                    spec.immunity_days
                        .map(|d| i.over_at(spec, ctx.day_min) + f64::from(d) * ctx.day_min),
                ));
            }
        }
        for (id, at, until) in over {
            self.illnesses.retain(|x| x.id != id);
            self.immune.insert(id, until);
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(BodyEventKind::Recovered { id }, Some(Cause::Illness), at);
        }
        self.immune.retain(|_, u| u.is_none_or(|u| u > now_min));
    }

    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn sleep_step(
        &mut self,
        minutes: f64,
        now_min: f64,
        act: &BodyAction,
        ctx: &StepCtx,
        p: &BodyParams,
        dice: &DiceSource,
        key: &RollKey,
        out: &mut Vec<BodyEvent>,
    ) {
        let at = self.t_s;
        let asleep = self.needs.sleep.asleep_at(now_min);
        if self.asleep_told && !asleep {
            self.asleep_told = false;
            let stage = sleep_stage((now_min - self.needs.sleep.since).max(0.0));
            let lvl = self.needs_view(ctx, p).sleep_level;
            let total = inertia_min(stage, lvl, p);
            self.woke = Some(Woke {
                stage,
                total_min: total,
                left_min: total,
            });
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(BodyEventKind::Woke, Some(Cause::Rested), at);
        } else if !self.asleep_told && asleep {
            self.asleep_told = true;
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(BodyEventKind::FellAsleep, Some(Cause::Exhausted), at);
        }
        if !asleep && self.vit.conscious() && !self.water.in_water {
            let nv = self.needs_view(ctx, p);
            let posture = match self.posture {
                Posture::LieDown | Posture::LieUp => DozePosture::Lying,
                Posture::Sit | Posture::Kneel => DozePosture::Sitting,
                _ if act.met.unwrap_or(1.0) > 1.5 => DozePosture::Moving,
                _ => DozePosture::Standing,
            };
            let ph = crate::sleep::involuntary_chance(nv.sleepy_pm, posture, self.arousal.level, p);
            if ph > 0.0 {
                let pstep =
                    1.0 - we_core::math::powf(1.0 - ph.min(1.0), minutes * 60.0 / DOZE_HAZARD_S);
                if f64::from(dice.roll(&key.sub(("doze", self.ms_key())), 10_000))
                    <= (pstep * 10_000.0).round()
                {
                    let q = crate::sleep::sleep_quality(
                        act.bare_ground,
                        self.thermal.core_c,
                        self.pain,
                        act.ambient_db,
                        p,
                    );
                    self.needs.sleep =
                        self.needs
                            .sleep
                            .apply_sleep(now_min, 8.0 * ctx.day_min / 24.0, Some(q));
                    self.asleep_told = true;
                    Sink {
                        epoch: self.epoch,
                        out,
                    }
                    .push(
                        BodyEventKind::FellAsleep,
                        Some(Cause::Exhausted),
                        at,
                    );
                }
            }
        }
    }

    // ----- commands -----

    /// Eat food (kcal, water in it).
    pub fn eat(&mut self, kcal: f64, water_ml: f64) {
        self.needs.reserves.eat(kcal, water_ml);
    }

    /// Drink water; dirty water may carry a waterborne illness (rolled with the body's dice).
    pub fn drink(&mut self, ml: f64, sea: bool, dirty: bool, p: &BodyParams) -> Option<IllnessId> {
        self.needs.reserves.drink(ml, sea);
        self.blood.drank_ml += ml;
        if !dirty {
            return None;
        }
        let dice = self.dice();
        let key = self.key().sub(("dirty", self.ms_key()));
        let waterborne: Vec<IllnessId> = p
            .illnesses
            .iter()
            .filter(|(_, s)| s.waterborne)
            .map(|(k, _)| *k)
            .collect();
        waterborne
            .into_iter()
            .find(|&id| self.catch(id, 1, 1.0, p, &dice, &key))
    }

    /// Alcohol: grams of ethanol, fed or fasted.
    pub fn alcohol(&mut self, g: f64, fed: bool) {
        let m = self.now_min();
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

    /// Fall asleep for 'minutes' (None = 8 h of the world day).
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
        let m = minutes.unwrap_or(8.0 * ctx.day_min / 24.0);
        self.needs.sleep = self.needs.sleep.apply_sleep(self.now_min(), m, quality);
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
        self.wounds.retain(|x| x.id != w.id);
        self.wounds.push(w);
    }

    /// A we-checks wound record (from resolve_damage).
    pub fn add_check_wound(&mut self, w: &we_checks::actor::Wound, out: &mut Vec<BodyEvent>) {
        let now = self.now();
        self.add_wound(Wound::from_check(w, now), out);
    }
}
