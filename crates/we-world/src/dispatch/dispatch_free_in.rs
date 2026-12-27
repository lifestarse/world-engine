use super::*;

impl<S: EventStore> Engine<S> {
    /// A person whose stored data make no character sheet: a gap, once per person. His act is
    /// judged without skills.
    pub(in super::super) fn no_sheet(&mut self, person: PersonId, e: &we_sim::SimError) {
        let ev = we_sim::action::sheet_gap(&mut self.st, person, e);
        self.log_sim(ev.into_iter().collect());
    }

    /// The free act of a person, inside a scene when `scene` is given (w3 3.12 step 4 "free
    /// act"): the step length bounds the act, the scene cast are its observers (with the levels
    /// at which each perceives the actor this moment) and an actor out of arm's reach is not in
    /// reach of the act. A thing a role names is in reach only where it is (`item_reach`), outside
    /// scenes from where the act has led the actor by then (`reach_along`).
    pub(crate) fn dispatch_free_in(
        &mut self,
        c: ControllerId,
        person: PersonId,
        frame: &Frame,
        scene: Option<&crate::scene::SceneRun>,
    ) -> FreeRun {
        let verb = frame.class.as_str().to_string();
        let actor = ActorId::Person(person);
        let fail = |verb: String| FreeRun {
            done: false,
            going: false,
            minutes: 1,
            seconds: 0.0,
            verb,
            feel: Feel::Refused,
            refusal: None,
            by_leave: false,
        };
        // The registry of the engine (built once, ACTS-10); the Arc keeps it borrowable while
        // the engine itself is changed below.
        let acts = Arc::clone(&self.acts);
        let (reg, cat) = (&acts.registry, &acts.catalog);
        let fams = match reg.families() {
            Ok(f) => f,
            Err(e) => {
                self.gap("world.dispatch.families", format!("{verb}: {e}"));
                return fail(verb);
            }
        };
        let mut facts = self.own_facts(person, cat, scene);
        if let Some(p) = self.st.people.get(person) {
            let site = p.core.site;
            if self.lux_of(site, self.st.now).is_none() {
                self.gap(
                    "world.dispatch.lux",
                    format!("{site:?}: light unknown, taken as dark"),
                );
            }
        }
        let mut roles = BTreeMap::new();
        let mut unbound = Vec::new();
        for (role, target) in &frame.roles {
            let key = match target {
                EntityRef::Me => Some(HKey::Actor(actor)),
                EntityRef::Known(h)
                | EntityRef::Stranger(h)
                | EntityRef::Thing(h)
                | EntityRef::Place(h) => self.sessions.get(&c).and_then(|s| s.resolve(h.0)),
            };
            let (id, kind) = match key {
                Some(HKey::Actor(a)) => (
                    TargetRef::Actor(a),
                    if a == actor {
                        EntityKind::Myself
                    } else {
                        EntityKind::Person
                    },
                ),
                Some(HKey::Item(i)) => (TargetRef::Item(i), EntityKind::Thing),
                Some(HKey::Place(p)) => (TargetRef::Place(p), EntityKind::Place),
                None => {
                    unbound.push(Unbound::role(*role, ref_name(target)));
                    continue;
                }
            };
            if facts.entities.contains_key(&id) {
                // A held thing keeps its facts; the role only names it.
                roles.insert(*role, RoleFill::Entity(id));
                continue;
            }
            if let TargetRef::Item(i) = id {
                // A thing named by a role has the facts of its item record (s11 3.8).
                let Some(it) = self.st.items.get(i) else {
                    self.gap(
                        "world.dispatch.item",
                        format!("{i:?}: named by a role, not in the item registry"),
                    );
                    unbound.push(Unbound::role(*role, ref_name(target)));
                    continue;
                };
                match thing_facts(
                    cat,
                    it,
                    self.open_state(&id),
                    self.st.attached.contains(&i),
                    actor,
                    false,
                    self.item_reach(actor, it, scene, self.act_place(actor, scene)),
                ) {
                    Ok(f) => {
                        facts.entities.insert(id.clone(), f);
                        roles.insert(*role, RoleFill::Entity(id));
                    }
                    Err(e) => {
                        self.gap("world.dispatch.thing", e);
                        unbound.push(Unbound::role(*role, ref_name(target)));
                    }
                }
                continue;
            }
            let seen = self.role_facts(cat, actor, kind, &id, scene);
            facts.entities.insert(id.clone(), seen);
            roles.insert(*role, RoleFill::Entity(id));
        }
        name_destination(cat, &frame.class, &mut roles, &unbound);
        let mut af = ActFrame {
            cls: frame.class.clone(),
            lemma: None,
            roles,
            unbound,
            source: we_contracts::scales::FrameSource::Free,
        };
        // A frame with no plan is refused by the attempt. In a scene no act leads elsewhere (below).
        if let (None, Ok(plan)) = (scene, we_acts::decompose(cat, &af)) {
            self.reach_along(cat, actor, &plan, &mut facts);
        }
        let fam_id = reg.route(cat, &frame.class);
        let family = fam_id
            .as_ref()
            .map(family_key)
            .unwrap_or_else(|| "core".to_string());
        let now = self.st.now;
        // A new act: the actor has left any attended work still in progress.
        self.acts_ext.router.cancel(actor);
        // An act that carries the actor to another place takes at least the minutes of his own way
        // there, as the Go move does. Nobody gets there without a walking speed or on a road nobody
        // knows, nor out of a scene: a scene is left by its Leave move (DECISIONS.md 54).
        let mut walk = None;
        // A walk that names neither a place to go to nor somebody or something to walk up to leads nowhere: it is
        // refused, not done where he stands. A name nobody could resolve keeps its own refusal.
        let to_somewhere = af
            .roles
            .contains_key(&we_contracts::scales::Role::Destination)
            || af.roles.values().any(|f| match f {
                RoleFill::Entity(TargetRef::Actor(a)) => *a != actor,
                RoleFill::Entity(TargetRef::Item(_)) => true,
                _ => false,
            });
        if NEEDS_A_WAY.contains(&verb.as_str()) && af.unbound.is_empty() && !to_somewhere {
            self.emit(WorldEvent::FamilyAct {
                actor,
                family,
                class: verb.clone(),
                done: false,
                seconds: 0.0,
            });
            return FreeRun {
                refusal: Some(RefuseReason::ThingNone),
                ..fail(verb)
            };
        }
        if let Some(to) = way_of(cat, &af, self.act_place(actor, scene)) {
            let road = scene.is_none().then(|| self.go_road(person, to, now));
            if road == Some(RoadTime::Unknown) {
                self.gap(GO_ROAD_GAP, GO_ROAD_ABOUT);
            }
            let Some(RoadTime::Minutes(minutes)) = road else {
                self.emit(WorldEvent::FamilyAct {
                    actor,
                    family,
                    class: verb.clone(),
                    done: false,
                    seconds: 0.0,
                });
                return FreeRun {
                    refusal: (road == Some(RoadTime::CannotWalk))
                        .then_some(RefuseReason::BodyPosture),
                    by_leave: scene.is_some(),
                    ..fail(verb)
                };
            };
            let way = Span::minutes((minutes.ceil() as i64).max(1));
            walk = Some((way, self.go_ground_gaps(person, to, now)));
        }
        // The staging and role binding below read the family states (the land store).
        acts.load_states(&self.st.acts);
        // The typed family facts of the world, staged on the family for this attempt (ACTS-1).
        let staged = self.stage_act(
            reg,
            cat,
            fam_id.as_ref(),
            person,
            &mut af,
            &mut facts,
            scene.map(|r| r.spec.step_seconds()),
        );
        let mut sheets = BTreeMap::new();
        match we_sim::action::sheet_of(&self.st, &self.or, person, now) {
            Ok(Some(sheet)) => {
                sheets.insert(actor, sheet);
            }
            Ok(None) => {}
            Err(e) => self.no_sheet(person, &e),
        }
        let roller = we_acts::system::SheetRoller {
            judge: &self.or.judge,
            dice: we_checks::dice::DiceSource::new(self.seed, we_checks::dice::DiceScope::Act),
            sheets: &sheets,
        };
        let observers: Vec<we_acts::notice::ObserverView> = scene
            .map(|run| observers_of(run, actor))
            .unwrap_or_default();
        let ctx = we_acts::system::AttemptCtx {
            cat,
            families: &fams,
            rules: Default::default(),
            now,
            step_s: scene.map(|r| r.spec.step_seconds()),
            roller: &roller,
            observers: &observers,
        };
        let mut report = self
            .st
            .acts
            .attempt(&ctx, &mut self.st.ids, actor, &facts, &af);
        let done = report.observation.done;
        let going = report.observation.going;
        let feel = report.observation.feel;
        let refusal = report.observation.refused.as_ref().map(|r| r.reason);
        let mut seconds = report.ledger.seconds;
        // The way is charged when the act did move him: a failed one leaves him where he is.
        let mut undecided = Vec::new();
        if let Some((way, ground)) = walk.filter(|_| moves(&report.contract, actor)) {
            seconds = seconds.max(way.as_seconds_f64());
            for fx in &mut report.contract {
                if let we_contracts::effect::Effect::Time { who, spent } = fx {
                    if *who == actor {
                        *spent = (*spent).max(way);
                    }
                }
            }
            undecided = ground;
        }
        // The things a staged act makes come with their mass and food state in the residue.
        let residue_makes = matches!(staged, residue::Staged::Material { .. });
        if residue_makes {
            if let Some(pid) = report.process {
                // A long act: its finished or broken-off contract must not make them again.
                self.acts_ext.staged_procs.insert(pid);
            }
        }
        let end = act_end(&report.contract, actor, now);
        let contract = typed::food_contract(&af.cls, residue_makes, &report.contract);
        self.apply_act_contract(&contract, residue_makes, end, "world.dispatch.effects");
        for (code, about) in undecided {
            self.gap(code, about);
        }
        self.settle_act(reg, &staged, actor, &af.cls, &report, &facts, now);
        self.emit(WorldEvent::FamilyAct {
            actor,
            family,
            class: verb.clone(),
            done,
            seconds,
        });
        // State an adapter keeps past the act lives only in the cache: a save would lose it.
        self.settle_adapters(&acts, &verb);
        let minutes = if seconds.is_finite() && seconds > 0.0 {
            (seconds / 60.0).ceil() as i64
        } else {
            1
        };
        FreeRun {
            done,
            going,
            minutes,
            seconds: if seconds.is_finite() {
                seconds.max(0.0)
            } else {
                0.0
            },
            verb,
            feel,
            refusal,
            by_leave: false,
        }
    }
}

impl<S: EventStore> Engine<S> {
    /// Whom a free act of plain going leads `actor` up to: the other person its frame names.
    pub(crate) fn walks_up_to(
        &self,
        c: ControllerId,
        actor: ActorId,
        frame: &Frame,
    ) -> Option<ActorId> {
        let class = frame.class.as_str();
        if class != "motion.approach" && !NEEDS_A_WAY.contains(&class) {
            return None;
        }
        let s = self.sessions.get(&c)?;
        frame.roles.values().find_map(|r| match r {
            EntityRef::Known(h) | EntityRef::Stranger(h) => match s.resolve(h.0)? {
                HKey::Actor(a) if a != actor => Some(a),
                _ => None,
            },
            _ => None,
        })
    }
}

/// Gives an act of moving the destination its `move_self` step reads when the frame names the place it
/// leads to in the role `place` or `patient` only. An act of another family can be about a place without
/// going there.
pub(in super::super) fn name_destination(
    cat: &ActsCatalog,
    class: &ClassId,
    roles: &mut BTreeMap<we_contracts::scales::Role, RoleFill>,
    unbound: &[Unbound],
) {
    use we_contracts::scales::Role;
    let Some(def) = cat.class(class) else { return };
    let moving = family_key(&def.family) == "motion"
        || ["move_self", "climb", "crawl", "violence.flee"].contains(&class.as_str());
    if !moving
        || !def.plan.iter().any(|s| s.prim == we_acts::Prim::MoveSelf)
        || roles.contains_key(&Role::Destination)
        || unbound.iter().any(|u| u.for_role(Role::Destination))
    {
        return;
    }
    let named = [Role::Place, Role::Patient]
        .iter()
        .filter_map(|r| roles.get(r))
        .find(|f| matches!(f, RoleFill::Entity(TargetRef::Place(_))))
        .cloned();
    if let Some(to) = named {
        roles.insert(Role::Destination, to);
    }
}

/// The place other than `here` where the plan of a frame leaves its actor: the destination of the last
/// `move_self` step that leads away. None = the act keeps him where he is.
pub(in super::super) fn way_of(
    cat: &ActsCatalog,
    af: &ActFrame,
    here: Option<PlaceId>,
) -> Option<PlaceId> {
    // A frame that has no plan moves nobody: the attempt refuses it with its reason.
    let plan = we_acts::decompose(cat, af).ok()?;
    plan.steps
        .iter()
        .rev()
        .filter(|s| s.prim == we_acts::Prim::MoveSelf)
        .find_map(
            |s| match s.entity(we_contracts::scales::Role::Destination) {
                Some(TargetRef::Place(p)) if Some(*p) != here => Some(*p),
                _ => None,
            },
        )
}

/// Whether a contract moves the actor to a place.
pub(in super::super) fn moves(contract: &[we_contracts::effect::Effect], actor: ActorId) -> bool {
    contract
        .iter()
        .any(|e| matches!(e, we_contracts::effect::Effect::Move { who, .. } if *who == actor))
}

/// When what `contract` reports of `who` from `from` on is over: its Time effect says how long the act, or
/// the reported tick of a long act, took. A long act that only starts, or is broken off, has none.
pub(in super::super) fn act_end(
    contract: &[we_contracts::effect::Effect],
    who: ActorId,
    from: Instant,
) -> Instant {
    let spent = contract.iter().rev().find_map(|e| match e {
        we_contracts::effect::Effect::Time { who: w, spent } if *w == who => Some(*spent),
        _ => None,
    });
    from.saturating_add(spent.unwrap_or(we_core::time::Span::ZERO))
}

/// The act facts of a thing from its item record (s11 3.8): the spec is its word, the props are the
/// catalogue union over its kind, word and states ("whole" adds none; a broken thing has no tool
/// props from its kind and word, DECISIONS 40), the mass and the owner are the record's, and it is
/// `mine` when `actor` owns it. `open`: the open state key acts gave it
/// (`WorldState.entity_states`: cut, cooked...). It is newer than the state of the record (a change
/// of the record clears it), so it is the `state` of the facts; the record's own state still holds
/// (a wet torch that was struck is wet), so the props of both count. How the thing is joined holds
/// next to its state and gives its props too: worn by the slot it is in, `attached` by
/// `WorldState::attached`. `held`: it is in the actor's hand. Err: the item state has no valid state
/// key.
pub(crate) fn thing_facts(
    cat: &ActsCatalog,
    it: &we_contracts::items::Item,
    open: Option<&StateKey>,
    attached: bool,
    actor: ActorId,
    held: bool,
    reach: bool,
) -> Result<EntityFacts, String> {
    let words = vec![it.spec.as_str().to_string()];
    let closed = match it.state {
        we_contracts::scales::ItemState::Whole => None,
        s => Some(
            StateKey::new(s.key()).map_err(|e| format!("{:?} state {}: {e}", it.id, s.key()))?,
        ),
    };
    let worn = matches!(
        it.at,
        we_contracts::items::ItemAt::Person {
            slot: we_contracts::scales::PersonSlot::Worn,
            ..
        }
    );
    let mut extra = open
        .map(|k| cat.props_of(&format!("state:{k}")).to_vec())
        .unwrap_or_default();
    for (joined, key) in [(worn, "state:worn"), (attached, "state:attached")] {
        if joined {
            extra.extend_from_slice(cat.props_of(key));
        }
    }
    let props = cat.thing_props(Some(it.kind), &words, closed.as_ref(), &extra);
    Ok(EntityFacts {
        kind: EntityKind::Thing,
        words,
        props,
        reach,
        held,
        mass_kg: Some(it.mass_kg),
        owner: it.owner,
        state: open.cloned().or(closed),
        mine: it.owner == Some(actor),
        item_kind: Some(it.kind),
    })
}
