use super::*;

impl<S: EventStore> Engine<S> {
    /// Applies a normalized intent: in a scene it waits for the moment, in the daily mode it runs now.
    pub(crate) fn apply_intent(
        &mut self,
        c: ControllerId,
        intent: &Intent,
        issues: &[IntentIssue],
    ) {
        self.note_unknown_light(c);
        let Some(s) = self.sessions.get_mut(&c) else {
            return;
        };
        let person = s.person;
        s.tick += 1;
        let kind = match &intent.choice {
            Choice::Move(id) => s
                .menu
                .iter()
                .find(|m| m.id == *id)
                .map(|m| m.kind.clone())
                .unwrap_or(MenuKind::Wait),
            Choice::Wait => MenuKind::Wait,
            Choice::Continue => MenuKind::Continue,
            Choice::Free(frame) => MenuKind::Free {
                frame: frame.clone(),
            },
        };
        let say = intent.speech.as_ref().map(|sp| {
            // Speech that came without words is voiced by the act's fixed line
            // (stage::act_line) rather than silently dropped.
            let t = sp
                .text
                .clone()
                .filter(|t| !t.0.trim().is_empty())
                .unwrap_or_else(|| {
                    we_contracts::perception::SpeechText(crate::stage::act_line(sp.act).to_string())
                });
            (t, sp.volume, sp.act)
        });
        let to = intent.speech.as_ref().and_then(|sp| match &sp.to {
            Some(we_contracts::control::SpeechTo::One(
                we_contracts::control::EntityRef::Known(h)
                | we_contracts::control::EntityRef::Stranger(h),
            )) => match s.resolve(h.0) {
                Some(HKey::Actor(a)) => Some(a),
                _ => None,
            },
            _ => None,
        });
        let in_scene = self
            .st
            .people
            .get(person)
            .is_some_and(|p| p.scene_held.is_some());
        s.decided();
        if in_scene {
            s.pending = Some(Pending { kind, say, to });
            return;
        }
        // The words are said where he stands now, before the act takes him anywhere.
        if let Some((text, volume, act)) = say {
            self.say_daily(person, &text, volume, act);
        }
        let now = self.st.now;
        let actor = ActorId::Person(person);
        let mut minutes: i64 = 1;
        let mut result: Option<OutcomeView> = None;
        if let Choice::Free(frame) = &intent.choice {
            let r = self.dispatch_free(c, person, frame);
            minutes = r.minutes.max(1);
            result = VerbKey::new(&r.verb).ok().map(|v| OutcomeView {
                verb: v,
                feel: r.feel,
                degree: None,
                refusal: r.refusal,
                issues: issues.to_vec(),
            });
        } else {
            match kind {
                MenuKind::World { verb, .. }
                    if crate::observe::SAFE_VERBS.contains(&verb.as_str()) =>
                {
                    // A safe verb (look around, listen, be silent) changes nothing: a minute passes.
                    minutes = 1;
                    result = VerbKey::new(&verb).ok().map(|v| OutcomeView {
                        verb: v,
                        feel: Feel::Done,
                        degree: None,
                        refusal: None,
                        issues: issues.to_vec(),
                    });
                }
                MenuKind::World { verb, target } => {
                    if let Ok(v) = VerbKey::new(&verb) {
                        let mut req = ActionRequest::new(actor, v.clone());
                        req.target = target.map(TargetRef::Actor);
                        let mut exec = we_sim::ports::LocalExecutor;
                        let (out, ev) =
                            we_sim::action::run(&mut self.st, &self.or, &mut exec, &req, Some(now));
                        self.log_sim(ev);
                        minutes = i64::from(out.cost.minutes).max(1);
                        self.emit(WorldEvent::Acted {
                            person,
                            verb: verb.clone(),
                            done: out.done,
                            minutes: out.cost.minutes,
                        });
                        result = Some(OutcomeView {
                            verb: v,
                            feel: if out.done { Feel::Done } else { Feel::Refused },
                            degree: out.degree,
                            refusal: None,
                            issues: issues.to_vec(),
                        });
                    }
                }
                MenuKind::Go { to } | MenuKind::Leave { to } => {
                    // Who cannot walk there stays where he is, and so does everybody on a road
                    // nobody knows: the attempt costs the minute.
                    let road = self.go_road(person, to, now);
                    if road == RoadTime::Unknown {
                        self.gap(GO_ROAD_GAP, GO_ROAD_ABOUT);
                    }
                    let undecided = self.go_ground_gaps(person, to, now);
                    let pace = self.go_pace(person, to, now);
                    let done = match road {
                        RoadTime::Minutes(m) => {
                            minutes = (m.ceil() as i64).max(1);
                            crate::engine::put(&mut self.st, actor, to)
                        }
                        RoadTime::CannotWalk | RoadTime::Unknown => false,
                    };
                    if done {
                        for (code, about) in undecided {
                            self.gap(code, about);
                        }
                        self.walked(person, minutes, pace);
                    }
                    self.emit(WorldEvent::Acted {
                        person,
                        verb: "go".into(),
                        done,
                        minutes: minutes as u32,
                    });
                    result = VerbKey::new("go").ok().map(|v| OutcomeView {
                        verb: v,
                        feel: if done { Feel::Done } else { Feel::Refused },
                        degree: None,
                        refusal: (road == RoadTime::CannotWalk)
                            .then_some(RefuseReason::BodyPosture),
                        issues: issues.to_vec(),
                    });
                }
                MenuKind::Wait | MenuKind::Continue => {
                    minutes = i64::from(self.cfg.scene.wait_min.max(1))
                }
                MenuKind::Link { .. } | MenuKind::Fight { .. } | MenuKind::Free { .. } => {}
            }
        }
        if let (Some(r), Some(s)) = (result, self.sessions.get_mut(&c)) {
            s.inbox.results.push(r);
        }
        self.busy(person, minutes);
    }

    /// The road of `person` to the neighbouring place `to` when he sets out at `at`, from the place
    /// whose exits his menu offers (`Engine::place_of`: the street for somebody off the graph).
    pub(crate) fn go_road(&self, person: PersonId, to: PlaceId, at: Instant) -> RoadTime {
        self.place_of(person)
            .map_or(RoadTime::Unknown, |(_, here)| {
                self.or.road_time(&self.st, person, here, to, at)
            })
    }

    /// The gaps (code, subject) of the open ground `person` crosses to the neighbouring place `to` at
    /// `at`: undecided mud or snow. A road that never leaves a building crosses none (`agents::road_outside`).
    pub(crate) fn go_ground_gaps(
        &self,
        person: PersonId,
        to: PlaceId,
        at: Instant,
    ) -> Vec<(&'static str, &'static str)> {
        match self.place_of(person) {
            Some((_, here))
                if we_sim::agents::road_outside(&self.st, &self.or, person, here, to) =>
            {
                self.or.road_ground_gaps(&self.st, person, at)
            }
            _ => Vec::new(),
        }
    }

    /// How fast `person` walks the road to the neighbouring place `to` when he sets out at `at`, m/s: the
    /// pace the minutes of `go_road` are read from, under the open sky when the road crosses open ground,
    /// else on the floors of the building. None = his speed is unknown.
    pub(crate) fn go_pace(&self, person: PersonId, to: PlaceId, at: Instant) -> Option<f64> {
        let (_, here) = self.place_of(person)?;
        let pace = we_sim::oracles::WalkPace::of(&self.st, &self.or, person, at)?;
        let open = we_sim::agents::road_outside(&self.st, &self.or, person, here, to);
        Some(if open {
            pace.outdoors_ms
        } else {
            pace.indoors_ms
        })
    }

    /// A walk of `minutes` from now is an act like every other daily verb: its effort is logged and he
    /// is on screen until its end, so the time on the road is no off-screen rest (DECISIONS.md 35).
    /// `pace_m_s` is the pace he walked at (`go_pace`).
    pub(in super::super) fn walked(
        &mut self,
        person: PersonId,
        minutes: i64,
        pace_m_s: Option<f64>,
    ) {
        use we_contracts::effect::Effect;
        use we_contracts::scales::NeedKey;
        // MET x 10 x minutes, as the world verbs report it (w1 3.10).
        let effort = pace_m_s
            .and_then(we_acts::walk_met)
            .and_then(|met| minutes.checked_mul((met * 10.0).round() as i64))
            .and_then(|x| i32::try_from(x).ok());
        let Some(delta) = effort else {
            self.gap(
                "world.control.walk",
                format!("{person:?}: no effort for {minutes} min at {pace_m_s:?} m/s"),
            );
            return;
        };
        let spent = Span::minutes(minutes);
        // One batch: the effort covers the minutes of the time effect beside it.
        let fx = [
            Effect::Need {
                who: person,
                need: NeedKey::Fatigue,
                delta,
            },
            Effect::Time {
                who: ActorId::Person(person),
                spent,
            },
        ];
        let end = self.st.now.saturating_add(spent);
        match we_sim::apply_effects(&mut self.st, &self.or, &fx, None, end) {
            Ok(ev) => self.log_sim(ev),
            Err(e) => self.gap("world.control.walk", e.to_string()),
        }
    }

    /// Speech outside a scene: everybody at the same place hears the words (rooms and yards are
    /// within the speech range of the daily mode); controllers there get it in their inbox.
    pub(in super::super) fn say_daily(
        &mut self,
        speaker: PersonId,
        text: &SpeechText,
        volume: Volume,
        act: we_contracts::scales::SpeechAct,
    ) {
        let budget = self.speech_budget(speaker, 60.0, volume);
        let Some((kept, cut)) = crate::stage::fit_speech(&text.0, budget, self.cfg.scene.say_over)
        else {
            return;
        };
        let Some(place) = self.st.whereabouts.place_of(ActorId::Person(speaker)) else {
            return;
        };
        let there: Vec<PersonId> = self
            .st
            .whereabouts
            .who_at(place)
            .into_iter()
            .filter_map(|a| a.person())
            .filter(|p| *p != speaker)
            .collect();
        for s in self.sessions.values_mut() {
            if there.contains(&s.person) {
                s.inbox.heard.push(crate::scene::HeardRaw {
                    from: Some(ActorId::Person(speaker)),
                    item: we_contracts::control::HeardItem {
                        from: None,
                        level: we_contracts::scales::HearLevel::Words,
                        act: Some(act),
                        text: Some(SpeechText(kept.clone())),
                        lang: None,
                        sound: None,
                        bearing: None,
                        volume: Some(volume),
                        to_me: false,
                    },
                });
                if act == we_contracts::scales::SpeechAct::Greeting && !s.known.contains(&speaker) {
                    s.known.push(speaker);
                }
            }
        }
        self.emit(WorldEvent::Said {
            speaker,
            place,
            listeners: there.len() as u32,
            cut,
        });
    }
}
