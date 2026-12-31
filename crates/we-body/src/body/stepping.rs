//! The fast, slow and daily steps of a body: effort, heat, water, blood, needs, drugs, healing, illness, sleep, pain, and wound sorting.

use super::*;
use crate::illness::ILL_DAY_MIN;
use we_checks::cold::P_REF_HPA;
use we_core::units::G0;

impl Body {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn fast_step(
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
        cold_j: &mut f64,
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
        // thermal: water and air heat loss weighted by the immersed share at this depth and posture
        let depth = env.depth_m.unwrap_or(0.0);
        let water_share = thermal::immersed_share(
            depth,
            self.profile.cm / 100.0,
            self.posture,
            p.cfg.swim_depth_frac,
        );
        let in_water = self.water.in_water;
        let bm = bac_mods(self.intox.bac_g_l);
        let fever = fever_c(&self.wounds, p) + self.illness_fever(p);
        // the reference pressure stands in for an unknown one, with a gap
        let p_rel = match env.pressure_hpa {
            Some(hpa) => hpa / P_REF_HPA,
            None => {
                if !in_water {
                    self.gaps.insert(DataGap::Pressure);
                }
                1.0
            }
        };
        // What he lies in for the most part tells how the species feels it.
        let around_c = if water_share >= 0.5 {
            env.water_c
        } else {
            env.air_c
        };
        let inp = ThermalIn {
            in_water: water_share >= 1.0,
            water_share,
            air_c: env.air_c,
            water_c: env.water_c,
            wind: env.wind_m_s.unwrap_or(0.0),
            rh: env.rh,
            heat_w_m2: env.heat_w_m2.unwrap_or(0.0),
            met,
            own_w_m2: Some(self.heat_w_m2(met)),
            extra_heat_w: act.extra_heat_w,
            t_set: 37.0 + fever,
            heat_loss: bm.heat_loss,
            endurance: full_caps(
                &self.phys,
                &self.wounds,
                &self.profile.old_wounds,
                &self.lost_parts,
                self.blood.lost_l,
                &self.state_mult_x(ctx, p, false, &exertion::effort_mods(self.effort.frac(), p)),
            )
            .endurance,
            p_rel,
            shift_c: self.profile.pop.shift_at(around_c),
            shell: self.shell(),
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
            if water_share < 1.0 && env.air_c.is_none() {
                self.gaps.insert(DataGap::AirTemp);
            }
            if water_share > 0.0 && env.water_c.is_none() {
                self.gaps.insert(DataGap::WaterTemp);
            }
        }
        if act.fire_heat_pain > self.thermal.heat_pain {
            self.thermal.heat_pain = act.fire_heat_pain.clamp(0.0, 1.0);
        }
        if th.gap_rh {
            self.gaps.insert(DataGap::Humidity);
        }
        *sweat_ml += th.sweat_ml;
        *cold_j += th.cold_j;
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
            // the reference gravity stands in for an unknown one, with a gap
            let g = env.gravity_ms2.unwrap_or_else(|| {
                self.gaps.insert(DataGap::Gravity);
                G0
            });
            let wi = WaterIn {
                posture: self.posture,
                depth_m: env.depth_m,
                wave_m: env.wave_m.unwrap_or(0.0),
                flow_ms: env.flow_ms.unwrap_or(0.0),
                cm: self.profile.cm,
                skill: self.profile.swim,
                buoyant: self.buoyant(env.water_density.unwrap_or(1000.0), g, p),
                met,
                trained: self.profile.apnea_trained,
                hand_exposure: self.thermal.hand_exposure,
                w_frac: self.effort.frac(),
                water_c: env.water_c,
                shift_c: self.profile.pop.shift_at(env.water_c),
                g_ms2: g,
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
        let ev0 = out.len();
        let lost_l = self.blood.lost_l;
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
        self.needs.reserves.bleed(self.blood.lost_l - lost_l);
        // A limb lost to ischaemia is a lasting loss of the part, and its wounds close of it.
        let mut lost_now: Vec<BodyPart> = Vec::new();
        for e in &out[ev0..] {
            if let BodyEventKind::LimbLost { part } = e.kind {
                lost_now.push(part);
            }
        }
        for part in lost_now {
            if !self.lost_parts.contains(&part) {
                self.lost_parts.push(part);
            }
            for w in self.wounds.iter_mut().filter(|w| w.part == part) {
                w.tourniquet_s = None;
                w.bleed_ml_min = 0.0;
            }
        }

        let blood_down = self.blood.keeps_down(v);
        // compression, and air too thin to breathe; under water the drowning counts alone
        let thin = if self.water.in_water && self.airway != AirwayState::Normal {
            0.0
        } else {
            crate::water::thin_air(env.o2_hpa, self.profile.pop.o2_home_hpa)
        };
        {
            let mut sink = Sink {
                epoch: self.epoch,
                out,
            };
            if let Some(a) = self
                .asph
                .step(&mut self.vit, h, at0, blood_down, thin, p, &mut sink)
            {
                if !self.water.in_water {
                    self.airway = a;
                }
            }
        }
        // carbon monoxide of smoke: held while FED >= CO_FED_FAINT, lethal at CO_FED_LETHAL
        if self.vit.alive && act.co_fed.is_finite() {
            if act.co_fed >= super::CO_FED_LETHAL {
                self.vit.die(
                    DeathCause::Asphyxia,
                    &mut Sink {
                        epoch: self.epoch,
                        out,
                    },
                    at1,
                );
            } else if act.co_fed >= super::CO_FED_FAINT {
                self.vit.faint(
                    LocCause::Co,
                    &mut Sink {
                        epoch: self.epoch,
                        out,
                    },
                    at1,
                );
            }
        }
        // arousal
        self.arousal.step(act.threat, h, at1, p);
        // s06 3.26 step 6: on land, alive, unconscious: unconscious_s += dt (every cause)
        if !self.water.in_water && self.vit.alive && self.vit.unconscious() {
            self.vit.unconscious_s += h;
        }
        let wake_loc = |vit: &mut Vitals, sink: &mut Sink<'_>| {
            let c = vit.loc_cause.map_or(Cause::Rested, cause_of_loc);
            vit.wake(c, sink, at1);
        };
        // waking from shock after shock_wake_s with the class back below 3 and status not Unconscious/Dead
        if self.vit.loc_cause == Some(LocCause::Shock)
            && crate::bleeding::shock_class_of(self.blood.lost_l, v) < 3
            && !blood_down
            && self.vit.unconscious_s >= p.shock_wake_s
        {
            wake_loc(
                &mut self.vit,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
            );
        }
        // waking from blood loss when below the faint threshold again (transfusion/restoration)
        if self.vit.loc_cause == Some(LocCause::BloodLoss) && self.vit.alive && !blood_down {
            wake_loc(
                &mut self.vit,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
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
            wake_loc(
                &mut self.vit,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
            );
        }
        // CO faint lifts once the smoke dose falls below the faint line
        if self.vit.loc_cause == Some(LocCause::Co)
            && self.vit.alive
            && !blood_down
            && (!act.co_fed.is_finite() || act.co_fed < super::CO_FED_FAINT)
        {
            wake_loc(
                &mut self.vit,
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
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

    pub(super) fn illness_fever(&self, p: &BodyParams) -> f64 {
        let t = self.now_min();
        // a severe food poisoning brings a mild fever [unverified]
        let meal = if self.poisonings.iter().any(|c| c.severe && c.is_sick(t)) {
            1.0
        } else {
            0.0
        };
        self.illnesses
            .iter()
            .filter(|i| {
                p.illnesses
                    .get(&i.id)
                    .is_some_and(|s| i.stage(s, t) == Stage::Sick)
            })
            .map(|i| ill_fever(i.severe))
            .fold(meal, f64::max)
    }

    /// \[NEW\] The food poisonings over a step: the first sign and the end as events at their own minutes, and the water
    /// lost, ml. The loss is linear in time, so the length of the steps does not change it. The vomit is not counted as
    /// pending: its water is inside `FoodPoisoning::fluid_ml`.
    pub(super) fn poison_step(
        &mut self,
        start_min: f64,
        now_min: f64,
        out: &mut Vec<BodyEvent>,
    ) -> f64 {
        let ep = epoch_min(self.epoch);
        let id = IllnessId::named(FOOD_POISONING);
        let mut ml = 0.0;
        let mut sink = Sink {
            epoch: self.epoch,
            out,
        };
        for c in &mut self.poisonings {
            let (a, z) = (c.starts_at(), c.ends_at());
            ml += (now_min.min(z) - start_min.max(a)).max(0.0) * c.fluid_ml / c.duration_min;
            if !c.told && now_min >= a {
                c.told = true;
                let at = (a.max(start_min) - ep) * 60.0;
                sink.push(BodyEventKind::FellIll { id }, Some(Cause::Poison), at);
                sink.push(BodyEventKind::Vomit, Some(Cause::Poison), at);
            }
            if now_min >= z {
                sink.push(
                    BodyEventKind::Recovered { id },
                    Some(Cause::Poison),
                    (z - ep) * 60.0,
                );
            }
        }
        self.poisonings.retain(|c| now_min < c.ends_at());
        ml
    }

    pub(super) fn on_thermal(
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
                let id = WoundId::derived(("frost", self.id, part, sev, since.total_ms()));
                // Replace a lighter or equal frost wound of the part by this new episode (fresh id and
                // dice); keep a worse open one rather than stacking a lighter bite on it.
                let worse_open = self
                    .wounds
                    .iter()
                    .any(|w| w.part == part && w.kind == WoundKind::Frost && w.severity > sev);
                let lighter =
                    |w: &Wound| w.part == part && w.kind == WoundKind::Frost && w.severity <= sev;
                let grown: Vec<(u8, f64)> = (self.wounds.iter().filter(|w| lighter(w)))
                    .map(|w| (w.severity, w.healed))
                    .collect();
                self.wounds.retain(|w| !lighter(w));
                if !worse_open {
                    self.needs.reserves.hurt(sev, grown.into_iter());
                    self.wounds
                        .push(Wound::new(id, part, WoundKind::Frost, sev, 0.0, since));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn slow_step(
        &mut self,
        minutes: f64,
        start_min: f64,
        met: f64,
        sweat_ml: f64,
        insensible: Option<f64>,
        cold_j: f64,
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
                cause_of_loc(LocCause::Alcohol),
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
        let purge_ml = self.poison_step(start_min, now_min, out)
            + self.illness_purge_ml(start_min, now_min, p);
        let losses = StepLosses {
            met,
            sweat_ml,
            vomit: std::mem::take(&mut self.vomit_pending),
            diuresis_ml: self.intox.take_diuresis_ml(),
            insensible_ml: insensible,
            extra_kcal_day: self.extra_kcal_day,
            purge_ml,
            cold_kcal: cold_j / crate::book::KCAL_J,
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
            let r = &self.needs.reserves;
            let (lacks_l, fed) = (r.water_def_ml / 1000.0, r.heals());
            let short = self.blood.rbc_lost_l;
            self.blood.restore(minutes, ctx.day_min, v, lacks_l, fed);
            let made_l = (short - self.blood.rbc_lost_l).max(0.0);
            self.needs.reserves.mend_kg += crate::needs::Reserves::blood_lean_kg(made_l);
        }
        // healing
        let nutrition = self.needs.reserves.heals();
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
            let open: Vec<(WoundId, u8, f64)> = self
                .wounds
                .iter()
                .map(|w| (w.id, w.severity, w.healed))
                .collect();
            step_healing(
                &mut self.wounds,
                start_min,
                minutes,
                &hc,
                &mut self.vit,
                &mut self.profile.old_wounds,
                &|m| (m - ep) * 60.0,
                &mut sink,
            );
            // What healed is new tissue: the ledger builds it at its next step.
            for (id, severity, was) in open {
                let is = (self.wounds.iter().find(|w| w.id == id)).map_or(1.0, |w| w.healed);
                let r = &mut self.needs.reserves;
                r.mend_kg += r.flesh_kg(severity) * (is - was).max(0.0);
            }
            self.wounds.extend(unfit);
        }
        let ids: Vec<WoundId> = self.wounds.iter().map(|w| w.id).collect();
        self.press.retain(|k, _| ids.contains(k));
        self.hands.retain(|k, _| ids.contains(k));
        // illness
        self.illness_step(start_min, now_min, p, &dice, &key, out);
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
    pub(super) fn pharma_step(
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
                cause_of_loc(LocCause::Substance),
                &mut Sink {
                    epoch: self.epoch,
                    out,
                },
                at,
            );
        }
    }

    /// \[NEW\] Water a human adult would lose by the bowel between two world minutes in the illnesses he has, ml: the
    /// episodes of a day run evenly over its sick hours, whatever the step.
    fn illness_purge_ml(&self, start_min: f64, now_min: f64, p: &BodyParams) -> f64 {
        self.illnesses
            .iter()
            .filter_map(|i| {
                let spec = p.illnesses.get(&i.id)?;
                let from = i.since + f64::from(spec.incubation_days) * ILL_DAY_MIN;
                let sick = (now_min.min(i.over_at(spec)) - start_min.max(from)).max(0.0);
                Some(p.cfg.diarrhea_ml * f64::from(spec.diarrhea_per_day) * sick / ILL_DAY_MIN)
            })
            .sum()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn illness_step(
        &mut self,
        start_min: f64,
        now_min: f64,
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
            let d0 = i.days_passed(start_min);
            let d1 = i.days_passed(now_min);
            for d in (d0 + 1)..=d1 {
                let day_min = i.since + d as f64 * ILL_DAY_MIN;
                let at = (day_min - ep) * 60.0;
                let st = i.stage(spec, day_min);
                if st == Stage::Sick {
                    if i.severe {
                        let pd = daily_p_roll(crate::illness::daily_death_p(spec, i.days));
                        if pd > 0
                            && dice.roll(
                                &key.sub(("ill", i.id, (i.since * 60_000.0) as i64, d)),
                                10_000,
                            ) <= pd
                        {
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
            if i.stage(spec, now_min) == Stage::Over {
                let at = (i.over_at(spec) - ep) * 60.0;
                over.push((
                    i.id,
                    at,
                    spec.immunity_days
                        .map(|d| i.over_at(spec) + f64::from(d) * ILL_DAY_MIN),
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
    pub(super) fn sleep_step(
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
            self.lie_down_to_sleep();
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
                    self.needs.sleep = self.needs.sleep.apply_sleep(
                        now_min,
                        crate::sleep::sleep_need_min(self.profile.age, ctx.day_min),
                        Some(q),
                    );
                    self.lie_down_to_sleep();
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

    /// Stable-partitions the wounds so the ones that fit the schema come first and returns their
    /// count; records `DataGap::WoundRow` when any does not fit (w1 3.15 c).
    pub(super) fn valid_wounds_first(&mut self) -> usize {
        if self.wounds.iter().all(Wound::fits_schema) {
            return self.wounds.len();
        }
        self.wounds.sort_by_key(|w| !w.fits_schema());
        self.gaps.insert(DataGap::WoundRow);
        self.wounds.iter().filter(|w| w.fits_schema()).count()
    }

    /// step_daily: exposure to sick contacts, each a day close by (one roll per illness), then a day of stepping.
    pub fn step_daily(
        &mut self,
        contacts_ill: &[(IllnessId, u32)],
        env: &we_contracts::body::BodyEnv,
        act: &BodyAction,
        ctx: &StepCtx,
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
    ) {
        let mut caught = Vec::new();
        for &(id, n) in contacts_ill {
            let met = p.illnesses.get(&id).map_or(0.0, |spec| {
                crate::contagion::hazard(spec, f64::from(n), 1.0)
            });
            if self.expose_on(id, met, self.ms_key(), ctx.day_min, p) {
                caught.push(id);
            }
        }
        for id in caught {
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(
                BodyEventKind::FellIll { id },
                Some(Cause::Illness),
                self.t_s,
            );
        }
        self.step(ctx.day_min * 60.0, env, act, ctx, p, out);
    }
}

pub(super) fn daily_p_roll(p: f64) -> u32 {
    (p * 10_000.0).round().clamp(0.0, 10_000.0) as u32
}
