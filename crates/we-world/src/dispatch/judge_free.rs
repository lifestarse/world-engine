//! \[NEW\] The one judge of a free act before it takes any time: a goal to go to, a door and hands that let him, somebody
//! who carries out what the act promises, then the law of its family. The act itself, a row of the menu and a townsman are
//! judged here. It changes nothing in the world.

use super::course::{Course, Keys, BUY};
use super::*;
use crate::control::{GO_ROAD_ABOUT, GO_ROAD_GAP};
use we_acts_social::things::XFacts;
use we_contracts::effect::FoodAt;
use we_contracts::items::ItemAt;
use we_contracts::keys::SpecKey;
use we_contracts::scales::Role;
use we_sim::oracles::RoadTime;

/// What is missing for a judgement, to be told by who acts; who only looks drops it.
pub(crate) type Gaps = Vec<we_core::gap::Gap>;

/// A note of something missing.
pub(super) fn note(gaps: &mut Gaps, code: &'static str, about: impl core::fmt::Display) {
    gaps.push(we_core::gap::Gap::new(code).about(about));
}

/// The leave of the door to do something, and how long it would take. Nothing outside the judges of `dispatch` makes one, so
/// what carries one has been judged.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct May {
    seconds: f64,
}

impl May {
    pub(super) fn of(seconds: f64) -> May {
        May { seconds }
    }

    pub(crate) fn seconds(self) -> f64 {
        self.seconds
    }
}

/// An act that may begin.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadyAct {
    pub way: ActWay,
    /// Where it leads him, and the minutes of his way there.
    pub road: Option<(PlaceId, i64)>,
}

/// What somebody who looks about sees of an act: the facts of his own body, his things and what is around him.
pub(crate) struct Look<'a> {
    fams: Families<'a>,
    /// The scene he is in.
    scene: Option<&'a crate::scene::SceneRun>,
    pub facts: we_acts::Facts,
    /// His character sheet, when he has one.
    sheets: BTreeMap<ActorId, we_checks::Actor>,
    /// Things that are in his hand only for this look, and the food in a store each of them is a piece of.
    pub(super) stored: BTreeMap<ItemId, HKey>,
    /// What an exchange would find around him, once an act asked for it: it is the same for all acts of one look.
    around: Around,
}

/// What an act is judged with beside its own words and the facts of who does it.
#[derive(Copy, Clone)]
pub(super) struct See<'a> {
    pub fams: &'a Families<'a>,
    /// The scene he is in.
    pub scene: Option<&'a crate::scene::SceneRun>,
    pub around: Option<&'a Around>,
    /// What his skill is rolled by; None = whether he could try is not asked.
    pub roller: Option<&'a dyn we_acts::system::SkillPort>,
}

/// What the world holds for an exchange of one person at a place (`exchange_at`), worked out for the first act that asks.
pub(crate) type Around = std::cell::OnceCell<(Option<PlaceId>, Result<XFacts, typed::NotStaged>)>;

impl<S: EventStore> Engine<S> {
    /// Whether an act may begin, and which way it goes. `af` has the class as `alias` gives it and its roles in ids of the
    /// world.
    pub(super) fn judge_ready(
        &self,
        person: PersonId,
        af: &ActFrame,
        terms: &ActTerms,
        facts: &ActFacts,
        scene: Option<&crate::scene::SceneRun>,
        gaps: &mut Gaps,
    ) -> Result<ReadyAct, RefuseReason> {
        let cat = &self.acts.catalog;
        let actor = ActorId::Person(person);
        let here = self.act_place(actor, scene);
        if self.acts.shut.contains(&af.cls) {
            return Err(RefuseReason::NoOutcome);
        }
        if is_going(cat, &af.cls) && af.unbound.is_empty() {
            // A walk that names neither a place to go to nor somebody or something to walk up to leads nowhere. A name
            // nobody could resolve keeps its own refusal.
            let goal = af.roles.get(&Role::Destination);
            let somebody = af.roles.values().any(|f| match f {
                RoleFill::Entity(TargetRef::Actor(a)) => *a != actor,
                RoleFill::Entity(TargetRef::Item(_)) => true,
                _ => false,
            });
            match goal {
                None if !somebody => return Err(RefuseReason::ThingNone),
                Some(RoleFill::Entity(TargetRef::Place(p))) if Some(*p) == here => {
                    return Err(RefuseReason::Already);
                }
                _ => {}
            }
        }
        // Who asks for work where nobody has any to give is told so.
        if row_store::asks_for_work(&af.cls)
            && we_sim::work::open_post(&self.st, &self.or, person, self.st.now).is_none()
        {
            return Err(RefuseReason::ThingNone);
        }
        let to = way_of(cat, af, here);
        // A thing ends at another place only when he goes there with it.
        if let Some(RoleFill::Entity(TargetRef::Place(p))) = af.roles.get(&Role::Destination) {
            if to.is_none() && Some(*p) != here && row_store::moves_thing(&af.cls) {
                return Err(RefuseReason::ThingNoReach);
            }
        }
        if to.is_some() && scene.is_none() {
            // Out of a cell nobody walks by an act of his own. In a scene the way out is refused below in any case.
            if we_sim::law::in_custody(&self.st, person) {
                return Err(RefuseReason::LawCustody);
            }
            if we_sim::marks::held_fast(&self.st, person, self.st.now).is_some() {
                return Err(RefuseReason::BodyHeld);
            }
        }
        if self.opens_locked(cat, af) {
            return Err(RefuseReason::ThingUnfit);
        }
        if let (
            Some(RoleFill::Entity(TargetRef::Item(thing))),
            Some(RoleFill::Entity(TargetRef::Item(into))),
        ) = (
            af.roles.get(&Role::Patient),
            af.roles.get(&Role::Destination),
        ) {
            if !self.st.items.fits(*thing, *into) {
                return Err(RefuseReason::PlaceNoRoom);
            }
        }
        let way = self.act_way(person, af, terms, facts, scene, gaps)?;
        // A verb of the world has the road of its own law.
        let to = to.filter(|_| !matches!(way, ActWay::Verb { .. }));
        let road = match to {
            None => None,
            Some(_) if scene.is_some() => return Err(RefuseReason::ExitByLeave),
            Some(to) => Some((to, self.road_or_why(person, to, gaps)?)),
        };
        Ok(ReadyAct { way, road })
    }

    /// The minutes of a way of an act (`way_minutes`), or why he does not get there.
    fn road_or_why(
        &self,
        person: PersonId,
        to: PlaceId,
        gaps: &mut Gaps,
    ) -> Result<i64, RefuseReason> {
        let now = self.st.now;
        match self.go_road(person, to, now) {
            RoadTime::CannotWalk => Err(RefuseReason::BodyPosture),
            RoadTime::Unknown => {
                note(gaps, GO_ROAD_GAP, GO_ROAD_ABOUT);
                Err(RefuseReason::PlaceNoRoad)
            }
            RoadTime::Minutes(m) => {
                let here = self.place_of(person).map(|(_, here)| here);
                if here.is_some_and(|here| self.or.barred(&self.st, person, here, to)) {
                    return Err(RefuseReason::PlaceLocked);
                }
                Ok((m.ceil() as i64).max(1))
            }
        }
    }

    /// What the hands still hold from an act before and this one does not name, as many things as it needs hands for: the
    /// flint after the fire, the half-eaten bread. They go out of the hand first (`we_sim::gear::out_of_hands`). What the
    /// engine of the act takes out of his hands by itself is not idle: the spade he goes on digging with.
    pub(super) fn idle_hands(
        &self,
        person: PersonId,
        see: &See<'_>,
        plan: &we_acts::Plan,
        af: &ActFrame,
        terms: &ActTerms,
        facts: &ActFacts,
    ) -> Vec<(ItemId, ItemAt)> {
        let idle = self.not_named(person, plan, af, facts);
        if idle.is_empty() {
            return idle;
        }
        let mut bound = af.clone();
        let see = See {
            scene: None,
            ..*see
        };
        match self.judge_as(person, &see, &mut bound, terms, facts.clone()) {
            Ok(_) => Vec::new(),
            Err(_) => self.not_named(person, plan, &bound, facts),
        }
    }

    /// The things in his hands that the roles do not name, as many as the act needs hands for.
    fn not_named(
        &self,
        person: PersonId,
        plan: &we_acts::Plan,
        af: &ActFrame,
        facts: &ActFacts,
    ) -> Vec<(ItemId, ItemAt)> {
        let cat = &self.acts.catalog;
        let named: BTreeSet<ItemId> = af
            .roles
            .values()
            .filter_map(|f| match f {
                RoleFill::Entity(TargetRef::Item(i)) => Some(*i),
                _ => None,
            })
            .collect();
        let asked = plan
            .steps
            .iter()
            .flat_map(|s| &cat.prim(s.prim).needs)
            .filter_map(|n| match n {
                we_acts::Need::Hands(n) => Some(usize::from(*n)),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let want = asked
            .max(named.len())
            .min(usize::from(we_body::locomotion::HANDS));
        let short = want.saturating_sub(usize::from(typed::usable_hands(af, facts)));
        let here = we_sim::agents::where_at(&self.st, person, self.st.now);
        we_sim::gear::out_of_hands(&self.st, person, short as u8, here, |it| {
            named.contains(&it.id)
        })
    }

    /// The facts of an act once the `idle` things are out of his hands.
    pub(super) fn with_hands_free(
        &self,
        person: PersonId,
        idle: &[(ItemId, ItemAt)],
        facts: &mut we_acts::Facts,
        gaps: &mut Gaps,
    ) {
        if idle.is_empty() {
            return;
        }
        let idle: Vec<ItemId> = idle.iter().map(|(id, _)| *id).collect();
        facts.body = self
            .facts_now(person, &self.acts.catalog, None, &idle, gaps)
            .body;
        for id in idle {
            if let Some(e) = facts.entities.get_mut(&TargetRef::Item(id)) {
                e.held = false;
            }
        }
    }

    /// What `person` could act on now, for the rows of his menu: himself, his things, the `people` and the
    /// `things` he sees. None = the families of this world do not load.
    pub(crate) fn look_about<'a>(
        &'a self,
        person: PersonId,
        people: &[ActorId],
        things: &[ItemId],
        scene: Option<&'a crate::scene::SceneRun>,
    ) -> Option<Look<'a>> {
        let cat = &self.acts.catalog;
        let me = ActorId::Person(person);
        let mut facts = self.facts_now(person, cat, scene, &[], &mut Gaps::new());
        let here = self.act_place(me, scene);
        for p in people {
            let id = TargetRef::Actor(*p);
            let seen = self.role_facts(cat, me, EntityKind::Person, &id, scene);
            facts.entities.insert(id, seen);
        }
        for it in things.iter().filter_map(|i| self.st.items.get(*i)) {
            let id = TargetRef::Item(it.id);
            if facts.entities.contains_key(&id) {
                continue;
            }
            let (open, tied) = (self.open_state(&id), self.st.attached.contains(&it.id));
            let reach = self.item_reach(me, it, scene, here);
            if let Ok(f) = thing_facts(cat, it, open, tied, me, false, reach) {
                facts.entities.insert(id, f);
            }
        }
        let fams = self.acts.registry.families().ok()?;
        let sheet = we_sim::action::sheet_of(&self.st, &self.or, person, self.st.now);
        Some(Look {
            sheets: sheet.ok().flatten().map(|s| (me, s)).into_iter().collect(),
            fams,
            scene,
            facts,
            stored: BTreeMap::new(),
            around: Around::new(),
        })
    }

    /// The time an act would take him, or why it would be refused: for a row of the menu, by the door and the judges the act
    /// itself goes through. Its class and its roles may be those a word or an offer gives it.
    pub(crate) fn judge_free(
        &self,
        person: PersonId,
        look: &Look<'_>,
        af: &ActFrame,
    ) -> Result<May, RefuseReason> {
        let key = |fill: &RoleFill| match fill {
            RoleFill::Entity(TargetRef::Actor(a)) => Some(HKey::Actor(*a)),
            RoleFill::Entity(TargetRef::Place(p)) => Some(HKey::Place(*p)),
            RoleFill::Entity(TargetRef::Item(i)) => {
                Some((look.stored.get(i).cloned()).unwrap_or(HKey::Item(*i)))
            }
            _ => None,
        };
        let roles: Keys = af.roles.iter().map(|(r, f)| (*r, key(f))).collect();
        let mut af = af.clone();
        let (real, other_word) = self.real_class(person, &af.cls, &roles, None);
        af.cls = real;
        if let Some(thing) = af
            .roles
            .get(&Role::Material)
            .cloned()
            .filter(|_| other_word)
        {
            af.roles.remove(&Role::Material);
            af.roles.insert(Role::Patient, thing);
        }
        match self.course(person, &af.cls, &roles, None, look.scene)? {
            Course::LayIn(into) => {
                let what = roles.get(&Role::Patient).and_then(|k| k.as_ref());
                self.goes_in(person, &af.cls, what, into)?;
                Ok(May::of(STOW_S as f64))
            }
            Course::Act | Course::Taken(_) => {
                self.judge_told(person, look, af, &ActTerms::default())
            }
            // A ware is named with its price (`judge_ware`).
            Course::Buy(..) | Course::Ware(_) => Err(RefuseReason::CostMoney),
        }
    }

    /// Whether he can buy so much of a food of the stall he stands before.
    pub(crate) fn judge_ware(
        &self,
        person: PersonId,
        look: &Look<'_>,
        at: FoodAt,
        (spec, grams): (SpecKey, u32),
    ) -> Result<May, RefuseReason> {
        let cls = ClassId::new(BUY).map_err(|_| RefuseReason::NoOutcome)?;
        let no = we_contracts::makeup::spec_no(spec.as_str()).ok_or(RefuseReason::ThingUnfit)?;
        let roles = Keys::from([(Role::Patient, Some(HKey::Lot { at, no }))]);
        let Course::Ware(ware) = self.course(person, &cls, &roles, None, look.scene)? else {
            return Err(RefuseReason::ThingUnfit);
        };
        let af = ActFrame {
            cls,
            lemma: None,
            roles: BTreeMap::new(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Menu,
        };
        let terms = ActTerms {
            ware: Some((ware.spec, grams)),
            ..ActTerms::default()
        };
        self.judge_told(person, look, af, &terms)
    }

    /// What the skills of the `sheets` are rolled by in an act.
    pub(super) fn roller<'a>(
        &'a self,
        sheets: &'a BTreeMap<ActorId, we_checks::Actor>,
    ) -> we_acts::system::SheetRoller<'a> {
        we_acts::system::SheetRoller {
            judge: &self.or.judge,
            dice: we_checks::dice::DiceSource::new(self.seed, we_checks::dice::DiceScope::Act),
            sheets,
        }
    }

    /// The judges behind the door, once his hands are free for the act.
    fn judge_told(
        &self,
        person: PersonId,
        look: &Look<'_>,
        mut af: ActFrame,
        terms: &ActTerms,
    ) -> Result<May, RefuseReason> {
        let (cat, me) = (&self.acts.catalog, ActorId::Person(person));
        let mut gaps = Gaps::new();
        let mut facts = look.facts.clone();
        let roller = self.roller(&look.sheets);
        let see = See {
            fams: &look.fams,
            scene: look.scene,
            around: Some(&look.around),
            roller: Some(&roller),
        };
        // In a scene no act leads elsewhere, and his hands are as they are.
        let plan = we_acts::decompose(cat, &af).ok();
        if let Some(plan) = plan.filter(|_| look.scene.is_none()) {
            self.reach_along(cat, me, &plan, &mut facts);
            if takes_hands(cat, &plan) {
                let idle = self.idle_hands(person, &see, &plan, &af, terms, &facts);
                self.with_hands_free(person, &idle, &mut facts, &mut gaps);
            }
        }
        self.judge_as(person, &see, &mut af, terms, facts)
    }

    /// The time of an act with the facts as they are, or why it would be refused. What the engine of its family takes
    /// for it stands in the roles afterwards.
    fn judge_as(
        &self,
        person: PersonId,
        see: &See<'_>,
        af: &mut ActFrame,
        terms: &ActTerms,
        mut facts: ActFacts,
    ) -> Result<May, RefuseReason> {
        let acts = &*self.acts;
        let (cat, me, scene) = (&acts.catalog, ActorId::Person(person), see.scene);
        let ready = self.judge_ready(person, af, terms, &facts, scene, &mut Gaps::new())?;
        let stage = match &ready.way {
            ActWay::Verb { verb, target, ware } => {
                let ask = VerbAsk {
                    verb,
                    target: target.clone(),
                    ware: ware.as_ref(),
                    args: None,
                };
                return self.judge_world_verb(person, &ask);
            }
            ActWay::Stage => true,
            ActWay::Table => false,
        };
        acts.load_states(&self.st.acts);
        let family = acts.registry.route(cat, &af.cls);
        let staged = self.stage_look(
            typed::StageAsk {
                person,
                family: family.as_ref(),
                amount: None,
                step_s: scene.map(|r| r.spec.step_seconds()),
                terms,
                stage,
                around: see.around,
            },
            af,
            &mut facts,
        );
        let out = if stage && staged == residue::Staged::No {
            Err(RefuseReason::NoOutcome)
        } else {
            we_acts::ActsStore::foresee(cat, see.fams, see.roller.map(|r| (r, me)), &facts, af)
        };
        for m in &acts.registry.material {
            m.unstage(&af.cls, me);
        }
        for f in &acts.registry.social {
            f.unstage(me, &af.cls);
        }
        acts.release_states();
        let road = ready.road.map_or(0.0, |(_, m)| m as f64 * 60.0);
        out.map(|s| May::of(s.max(road)))
    }
}
