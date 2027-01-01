//! Builds the full observation of a session and records the gap when a person decides in an unknown light.

use super::*;
use crate::dispatch::{care_class, is_fight_move, Ask, PURSUE};
use we_contracts::control::{Frame, NewsKind, StoreOf};
use we_contracts::keys::ClassId;

/// The menu's word for the act of calling out, and its class.
const CALL_FOR_HELP: &str = "call_for_help";
pub(crate) const CALL_CLASS: &str = "talk_society.call";

/// A thing worth drawing in a fight: one to strike, ward off or dress a wound with.
fn of_use_in_a_fight(sc: &we_links::Scene, t: &Target) -> bool {
    let Target::Item(i) = t else { return false };
    sc.items.get(i).is_some_and(|x| {
        we_links::fight::strike_key(x).is_some()
            || x.kind == we_contracts::scales::ItemKind::Shield
            || we_sim::ports::BANDAGE_SPECS.contains(&x.spec.as_str())
            || we_sim::ports::TOURNIQUET_SPECS.contains(&x.spec.as_str())
    })
}

/// Whether a verb of the catalogue does anything outside a scene when it names no target.
fn done_in_daily(verb: &str) -> bool {
    we_sim::action::entry(verb).is_none_or(|e| match e.handler {
        we_sim::action::Handler::Port(port, fixed) => we_sim::ports::carries_out(port, fixed),
        _ => true,
    })
}

/// Whom of the fight he fights: the one it began with between them who still stands.
fn main_foe(sc: &we_links::Scene, me: ActorId) -> Option<ActorId> {
    sc.society
        .begun
        .iter()
        .filter_map(|((by, on), b)| match me {
            m if m == *by => Some((b.moment, false, *on)),
            m if m == *on => Some((b.moment, true, *by)),
            _ => None,
        })
        .filter(|(_, _, foe)| {
            sc.actors
                .get(foe)
                .is_some_and(|x| x.alive && !x.unconscious && x.pos.is_some())
        })
        // Who has given himself up or run away is fought no longer.
        .filter(|(_, _, foe)| {
            use we_contracts::scales::FightStatus as St;
            let out = [St::Surrendered, St::Captive, St::Fled];
            sc.fight
                .as_ref()
                .is_none_or(|f| !out.into_iter().any(|x| f.has_status(*foe, x)))
        })
        .min()
        .map(|(_, _, foe)| foe)
}

impl<S: EventStore> Engine<S> {
    /// The row for a verb of care on himself (`target` None) or on somebody he sees, when he can do it now or once he has
    /// put away what his hands hold.
    fn care_draft(
        &self,
        me: PersonId,
        verb: &str,
        target: Option<(ActorId, EntityRef)>,
    ) -> Option<Draft> {
        let mut req = ActionRequest::new(ActorId::Person(me), VerbKey::new(verb).ok()?);
        req.target = target.map(|(a, _)| TargetRef::Actor(a));
        let verdict = we_sim::action::judge(&self.st, &self.or, &req);
        let no_hand = we_sim::action::RefusalCode::BodyNeeds.code();
        let full_hands = verdict.code.as_ref().is_some_and(|c| c.as_str() == no_hand);
        if !verdict.ok && !(full_hands && self.hands_can_be_freed(me)) {
            return None;
        }
        let who = target.map_or(EntityRef::Me, |(_, r)| r);
        Some(Draft {
            verb: verb.to_string(),
            class: MoveClass::Urgent,
            target: Some(who),
            target_kind: match target {
                Some(_) => TargetKind::Person,
                None => TargetKind::None,
            },
            cost: CostClass::Minutes,
            urgent: true,
            kind: MenuKind::Free {
                frame: Frame {
                    class: care_class(verb)?,
                    roles: BTreeMap::from([(we_contracts::scales::Role::Patient, who)]),
                    amount: None,
                    topic: None,
                    due_days: None,
                },
            },
        })
    }

    /// The row to lay away a dead person whose body lies here, when the ground, his tool and his strength allow it.
    fn bury_draft(&self, me: PersonId, item: ItemId, who: EntityRef) -> Option<Draft> {
        let class = ClassId::new("play_art_faith.bury").ok()?;
        self.acts.catalog.class(&class)?;
        let minutes = self.burial_minutes(me, item)?;
        Some(Draft {
            verb: "bury".into(),
            class: MoveClass::Action,
            target: Some(who),
            target_kind: TargetKind::Person,
            cost: stage::cost_class(minutes),
            urgent: false,
            kind: MenuKind::Free {
                frame: Frame {
                    class,
                    roles: BTreeMap::from([(we_contracts::scales::Role::Patient, who)]),
                    amount: None,
                    topic: None,
                    due_days: None,
                },
            },
        })
    }

    /// \[NEW\] The row to go for an animal.
    fn attack_draft(&self, beast: EntityRef) -> Option<Draft> {
        let class = ClassId::new("violence.attack").ok()?;
        self.acts.catalog.class(&class)?;
        Some(Draft {
            verb: "attack".into(),
            class: MoveClass::Action,
            target: Some(beast),
            target_kind: TargetKind::Person,
            cost: CostClass::Moments,
            urgent: false,
            kind: MenuKind::Free {
                frame: Frame {
                    class,
                    roles: BTreeMap::from([(we_contracts::scales::Role::Patient, beast)]),
                    amount: None,
                    topic: None,
                    due_days: None,
                },
            },
        })
    }

    /// \[NEW\] The animals about a place of the daily mode that he notices (`beasts_at`), each with the row to go for it.
    fn beasts_seen(
        &self,
        s: &mut Session,
        site: SiteId,
        here: PlaceId,
        view: &we_sim::senses::View<'_>,
        lux: Option<f64>,
    ) -> Vec<(SeenEntity, Option<Draft>)> {
        let mut out = Vec::new();
        for m in self.beasts_at(site, here) {
            let how = we_sim::senses::notice_body(&self.st, &self.or, view, lux, &m.seen_as());
            if !how.any() {
                continue;
            }
            let who = EntityRef::Stranger(Handle(s.handle(HKey::Actor(m.actor()))));
            let seen = SeenEntity {
                who,
                kind: EntityKind::Beast,
                level: how.seen,
                bearing: None,
                distance: Some(stage::dist_band(view.dist_m)),
                signs: Vec::new(),
                name: None,
                thing: None,
                // By the eye he knows what it is.
                what: SpecKey::new(&m.name)
                    .ok()
                    .filter(|_| how.seen >= SightLevel::Figure),
                side_sign: None,
                gesture: None,
            };
            out.push((seen, self.attack_draft(who)));
            if out.len() >= SEEN_MAX {
                break;
            }
        }
        out
    }

    /// Whether a wound of his bleeds.
    fn bleeds(&self, pid: PersonId) -> bool {
        let body = self.st.people.get(pid).and_then(|p| p.body.as_ref());
        body.is_some_and(|b| b.wounds.iter().any(we_body::bleeding::bleeding_active))
    }

    /// The row to call for help. Who has no voice left may try, and is told that no sound came.
    fn help_draft(&self) -> Option<Draft> {
        let class = ClassId::new(CALL_CLASS).ok()?;
        self.acts.catalog.class(&class)?;
        Some(Draft {
            verb: CALL_FOR_HELP.into(),
            class: MoveClass::Speech,
            target: None,
            target_kind: TargetKind::None,
            cost: CostClass::Moments,
            urgent: false,
            kind: MenuKind::Free {
                frame: Frame {
                    class,
                    roles: BTreeMap::new(),
                    amount: None,
                    topic: None,
                    due_days: None,
                },
            },
        })
    }

    /// What a wounded person can do for himself in the daily mode: dress the wound with what is at hand, press it with
    /// his hand while it bleeds, go to the healer of his settlement, call for help.
    fn care_drafts(&self, s: &mut Session, pid: PersonId) -> Vec<Draft> {
        let me = ActorId::Person(pid);
        let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) else {
            return Vec::new();
        };
        let open = b
            .wounds
            .iter()
            .any(|x| x.healed < 1.0 && x.treated == we_contracts::scales::Treatment::None);
        let bleeds = self.bleeds(pid);
        if !b.vit.conscious() || !(open || bleeds) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let healer = |h: PersonId, who: EntityRef| {
            let verb = we_sim::action::SEEK_CARE;
            let mut req = ActionRequest::new(me, VerbKey::new(verb).ok()?);
            req.target = Some(TargetRef::Actor(ActorId::Person(h)));
            let verdict = we_sim::action::judge(&self.st, &self.or, &req);
            verdict.ok.then(|| Draft {
                verb: verb.to_string(),
                class: MoveClass::Urgent,
                target: Some(who),
                target_kind: TargetKind::Person,
                cost: CostClass::Minutes,
                urgent: true,
                kind: MenuKind::World {
                    verb: verb.to_string(),
                    target: Some(TargetRef::Actor(ActorId::Person(h))),
                },
            })
        };
        if we_sim::ports::has_bandage_in_reach(&self.st, me, self.st.now) {
            out.extend(self.care_draft(pid, "bandage", None));
        }
        if bleeds {
            let ties = |x: &we_contracts::items::Item| {
                x.state != we_contracts::scales::ItemState::Broken
                    && we_sim::ports::TOURNIQUET_SPECS.contains(&x.spec.as_str())
            };
            let place = self.here_now(pid);
            if self.st.items.on(me).iter().any(|x| ties(x))
                || place.is_some_and(|p| self.st.items.at_place(p).iter().any(|x| ties(x)))
            {
                out.extend(self.care_draft(pid, "tourniquet", None));
            }
            out.extend(self.care_draft(pid, we_sim::action::PRESS, None));
        }
        // The same healer a person without a controller goes to.
        if let Ok(h) = we_sim::care::healer_for(&self.st, pid, self.st.now).map(|h| h.who) {
            let who = self.person_ref(s, pid, h).0;
            out.extend(healer(h, who));
        }
        out.extend(self.help_draft());
        out
    }

    /// What a person sees of the state of a thing: its matter as it is now. A hand's breadth away he also feels whether it
    /// is cold to him.
    pub(super) fn matter_signs(
        &self,
        me: PersonId,
        it: &we_contracts::items::Item,
    ) -> Vec<we_contracts::body::VisibleSign> {
        self.lump_seen(it)
            .map_or_else(Vec::new, |l| self.lump_signs(me, it.spec.as_str(), &l))
    }

    /// The signs of a lump that is a thing of this spec to a person who feels it. What is dry by its make-up (grain, wood)
    /// has not dried out.
    pub(super) fn lump_signs(
        &self,
        me: PersonId,
        spec: &str,
        lump: &we_contracts::lump::Lump,
    ) -> Vec<we_contracts::body::VisibleSign> {
        use we_contracts::body::VisibleSign::DriedOut;
        use we_contracts::lump::Lump;
        let p = self.st.people.get(me);
        // A body is cold beside a living one, any other thing beside the air about it.
        let warm_k = if lump.was.is_some() {
            p.and_then(|p| p.body.as_ref())
                .map(|b| b.thermal.core_c + 273.15)
        } else {
            let here = self.here_now(me);
            p.and_then(|p| we_sim::air::air_at(&self.st, &self.or, p.core.site, here, self.st.now))
                .and_then(|air| Some(air.air_c? + 273.15))
        };
        let mut signs = lump.signs(warm_k);
        let dry_by_nature = signs.contains(&DriedOut)
            && Lump::of_spec(spec, 1.0, None, self.st.now)
                .is_some_and(|new| new.signs(None).contains(&DriedOut));
        if dry_by_nature {
            signs.retain(|v| *v != DriedOut);
        }
        signs
    }

    /// How strong the smell of rot is to a person at a place, by the gas that comes out of all that lies there open and of
    /// what the people there have on them, and by the air it goes into: the air of a room that changes, or the wind over
    /// the ground between. What he has on him himself is nearer to his nose than the rest.
    fn rot_smell(
        &self,
        me: PersonId,
        here: PlaceId,
        site: SiteId,
        senses: &Senses,
    ) -> Option<Band4> {
        use we_contracts::items::ItemAt;
        use we_contracts::lump::Bed;
        let g = self.graphs.get(&site)?;
        let people = self.who_is_at(here);
        let (mut own, mut others) = (0.0, 0.0);
        for it in self.st.items.iter() {
            let Some(lump) = it.lump.as_ref() else {
                continue;
            };
            let sum = match &it.at {
                // The air goes through stones, not through earth.
                ItemAt::Place { holder, .. }
                    if *holder == here && (!it.hidden || lump.bed == Bed::Stones) =>
                {
                    &mut others
                }
                ItemAt::Place { .. } => continue,
                at => match self.st.items.root(at).and_then(|r| r.holder_actor()) {
                    Some(ActorId::Person(p)) if p == me => &mut own,
                    Some(ActorId::Person(p)) if people.contains(&p) => &mut others,
                    _ => continue,
                },
            };
            *sum += self.stench_kg_s(it).unwrap_or(0.0);
        }
        if !(own + others > 0.0) {
            return None;
        }
        let kg_m3 = if g.indoors(here) {
            let m3 = g.place(here)?.area_m2? * ROOM_HIGH_M;
            (own + others) / (m3 * we_environ::stock::ach(false) / 3600.0)
        } else {
            let w = we_sim::sky::outside_weather(&self.st, &self.or, site, self.st.now)?;
            let far = g.apart_m(here).map_or(0.0, |d| {
                others / plume_m3_s((d / 2.0).max(ON_HIM_M), w.wind_m_s)
            });
            own / plume_m3_s(ON_HIM_M, w.wind_m_s) + far
        };
        rot_band(kg_m3, senses)
    }

    /// The fire or the laid stack of a place. A flame is seen in the dark, embers and wood by the light there is.
    fn fires_seen(
        &self,
        s: &mut Session,
        here: PlaceId,
        senses: &Senses,
        lux: Option<f64>,
        apart: Option<f64>,
    ) -> Option<SeenEntity> {
        use we_contracts::body::{visible_at, ViewRange, VisibleSign};
        let fire = self.fire_seen(here)?;
        let lux = if fire.signs.contains(&VisibleSign::Burning) {
            lux.unwrap_or(0.0).max(FLAME_LUX)
        } else {
            lux?
        };
        let level = we_perception::senses::light::sight_level(
            apart.map_or(1.0, |d| (d / 2.0).max(1.0)),
            we_core::math::powf(fire.kg.max(0.0) / 1000.0, 1.0 / 3.0),
            lux * senses.lux_factor,
            1.0,
            senses.sight,
            false,
            false,
        );
        (level > SightLevel::None).then(|| SeenEntity {
            // A frame names a fire by its place.
            who: EntityRef::Place(Handle(s.handle(HKey::Place(here)))),
            kind: EntityKind::Thing,
            level,
            bearing: None,
            distance: apart.map(stage::dist_band),
            signs: visible_at(&fire.signs, ViewRange::of_sight(level)),
            name: None,
            thing: Some(ThingClass::Fire),
            what: fire.what,
            side_sign: None,
            gesture: None,
        })
    }

    /// The places on fire by the ledger of hazards that a person sees from `here`: his own, and in the open those along the
    /// streets. A flame is seen in the dark.
    fn burning_places(
        &self,
        s: &mut Session,
        here: PlaceId,
        site: SiteId,
        senses: &Senses,
    ) -> Vec<SeenEntity> {
        use we_contracts::body::{visible_at, ViewRange, VisibleSign};
        let (Some(g), Some(x)) = (self.graphs.get(&site), self.st.sites.get(site)) else {
            return Vec::new();
        };
        let now = x.ledger_minute(self.st.epoch, self.st.now);
        if x.hazards.burning.is_empty() {
            return Vec::new();
        }
        let mut near = we_space::graph::open_ways(&g.graph, here, &Default::default());
        near.insert(here, 0.0);
        let mut out: Vec<SeenEntity> = Vec::new();
        for (place, way_m) in near {
            let burns = x.hazards.burning.get(&place);
            if !burns.is_some_and(|b| b.burning_at(now)) {
                continue;
            }
            // He stands before it as far as the place is wide, or as it is away.
            let wide = g
                .place(place)
                .and_then(|p| p.area_m2)
                .map_or(ROOM_HIGH_M, |a| a.max(1.0).sqrt())
                .max(way_m);
            let level = we_perception::senses::light::sight_level(
                wide,
                ROOM_HIGH_M,
                FLAME_LUX * senses.lux_factor,
                1.0,
                senses.sight,
                false,
                false,
            );
            let who = EntityRef::Place(Handle(s.handle(HKey::Place(place))));
            if level == SightLevel::None || out.iter().any(|e| e.who == who) {
                continue;
            }
            out.push(SeenEntity {
                who,
                kind: EntityKind::Thing,
                level,
                bearing: None,
                distance: Some(stage::dist_band(wide)),
                signs: visible_at(&[VisibleSign::Burning], ViewRange::of_sight(level)),
                name: None,
                thing: Some(ThingClass::Fire),
                what: None,
                side_sign: None,
                gesture: None,
            });
        }
        out
    }

    /// What is seen of a dead body that lies at a place.
    fn remains_signs(
        &self,
        me: PersonId,
        item: ItemId,
        here: PlaceId,
        site: SiteId,
        level: SightLevel,
    ) -> Vec<we_contracts::body::VisibleSign> {
        use we_contracts::body::{visible_at, ViewRange, VisibleSign};
        use we_contracts::scales::{PlaceMedium, Posture};
        let wet = self
            .graphs
            .get(&site)
            .and_then(|g| g.place(here))
            .is_some_and(|p| p.medium == PlaceMedium::Water);
        let lies = if wet {
            VisibleSign::InWater
        } else {
            VisibleSign::Posture(Posture::LieUp.arena(false))
        };
        let mut signs = vec![lies, VisibleSign::Still];
        if let Some(it) = self.st.items.get(item) {
            signs.extend(self.matter_signs(me, it));
        }
        visible_at(&signs, ViewRange::of_sight(level))
    }

    /// \[NEW\] The people at his place outside a scene whom he notices, by id, and whether they are dead. Who hides from him
    /// is not among them.
    pub(super) fn people_noticed(
        &self,
        view: &we_sim::senses::View<'_>,
        lux: Option<f64>,
    ) -> Vec<(bool, PersonId, we_sim::senses::Noticed)> {
        let me = ActorId::Person(view.who);
        let mut out = Vec::new();
        for o in self.who_is_at(view.here) {
            let Some(x) = self.st.people.get(o).filter(|_| o != view.who) else {
                continue;
            };
            let dead = !x.core.alive;
            let how = we_sim::senses::notice(&self.st, &self.or, view, lux, o, dead);
            if how.any() && !self.st.hidden_from(ActorId::Person(o), me) {
                out.push((dead, o, how));
            }
        }
        out
    }

    /// \[NEW\] The gesture somebody makes outside a scene. It is seen while its minute lasts: a daily decision takes at
    /// least one.
    pub(super) fn gesture_shown(&self, who: PersonId) -> Option<GestureKind> {
        let fresh = self.st.now.saturating_add(Span::minutes(-1));
        let mut signals = self.st.marks.signals.iter().rev();
        signals
            .find(|g| g.from == ActorId::Person(who) && g.at >= fresh)
            .map(|g| g.gesture)
    }

    /// \[NEW\] The rule of `noticed_ref`: is it told who he is?
    pub(super) fn told_who(
        &self,
        me: PersonId,
        other: PersonId,
        how: we_sim::senses::Noticed,
    ) -> bool {
        let home = |p: PersonId| self.st.people.get(p).and_then(|x| x.ext.home);
        how.seen >= SightLevel::Figure
            || how.touched
            || (home(me).is_some() && home(me) == home(other))
    }

    /// \[NEW\] Who it is that he notices so. A figure or a hand on him tells; whom he only hears or makes out as a shape he
    /// knows when they live under one roof, by the step and the breath. Anybody else is a stranger under a handle that
    /// does not betray him.
    pub(crate) fn noticed_ref(
        &self,
        s: &mut Session,
        me: PersonId,
        other: PersonId,
        how: we_sim::senses::Noticed,
    ) -> (EntityRef, Option<String>) {
        if self.told_who(me, other, how) {
            return self.person_ref(s, me, other);
        }
        let unseen = HKey::Unseen(ActorId::Person(other));
        (EntityRef::Stranger(Handle(s.handle(unseen))), None)
    }

    /// The things that lie open at a place of the daily mode and are seen or found by their echo, the largest first.
    fn things_seen(
        &self,
        s: &mut Session,
        me: PersonId,
        here: PlaceId,
        view: &we_sim::senses::View<'_>,
        lux: Option<f64>,
        shown: &[ItemId],
    ) -> Vec<SeenEntity> {
        use we_contracts::body::{visible_at, ViewRange};
        // He goes about the place, so a thing is met as from half way.
        let (senses, d) = (&view.senses, (view.dist_m / 2.0).max(1.0));
        // Without a light that is known his eyes find nothing.
        let lux = lux.unwrap_or(0.0);
        let by_echo = view.finds(d);
        let mut lies: Vec<_> = self.st.items.at_place(here);
        // What he found in the boxes here he knows of.
        let found = we_sim::search::known_inside(&self.st, ActorId::Person(me), here);
        lies.extend(found.into_iter().filter_map(|i| self.st.items.get(i)));
        lies.retain(|it| !it.hidden && !shown.contains(&it.id));
        lies.sort_by(|a, b| b.mass_kg.total_cmp(&a.mass_kg).then(a.id.cmp(&b.id)));
        let mut out = Vec::new();
        for it in lies {
            if out.len() >= SEEN_MAX {
                break;
            }
            // As long as a block of water of its mass.
            let size = we_core::math::powf(it.mass_kg.max(0.0) / 1000.0, 1.0 / 3.0);
            let level = we_perception::senses::light::sight_level(
                d,
                size,
                lux * senses.lux_factor,
                1.0,
                senses.sight,
                false,
                false,
            );
            if level == SightLevel::None && !by_echo {
                continue;
            }
            let was = it.lump.as_ref().is_some_and(|l| l.was.is_some());
            out.push(SeenEntity {
                who: EntityRef::Thing(Handle(s.handle(HKey::Item(it.id)))),
                kind: EntityKind::Thing,
                level,
                bearing: None,
                distance: Some(stage::dist_band(view.dist_m)),
                signs: visible_at(&self.matter_signs(me, it), ViewRange::of_sight(level)),
                name: None,
                thing: Some(if was {
                    ThingClass::Body
                } else {
                    ThingClass::Item
                }),
                what: SpecKey::new(it.spec.as_str()).ok(),
                side_sign: None,
                gesture: None,
            });
        }
        out
    }

    /// Builds the observation of a session and stores its menu in the session.
    pub(crate) fn build_observation(&self, s: &mut Session) -> Result<Observation, ControlError> {
        let pid = s.person;
        let me = ActorId::Person(pid);
        let p = self
            .st
            .people
            .get(pid)
            .ok_or_else(|| ControlError::Observation("no person".into()))?;
        // He is not asked before he arrives, and the street of the town he left is not what he sees.
        if p.on_road() {
            return Err(ControlError::Observation(
                "on the road between settlements".into(),
            ));
        }
        let (_, here) = self
            .place_of(pid)
            .ok_or_else(|| ControlError::Observation("the person is nowhere".into()))?;
        let lt = self.st.clock_of(pid).local(self.st.now);
        let (date, lat) = self
            .local_date(p.core.site)
            .map_or((None, 0.0), |(d, lat)| (d.ok(), lat));
        let (season, doy, year) =
            stage::calendar_view(date.as_ref(), lat, p.literacy.is_some_and(|l| l > 0));
        let time = PerceivedTime {
            part: stage::day_part(lt.minute, lt.day_minutes),
            season,
            day_of_year: doy,
            year,
        };
        let run = p.scene_held.and_then(|id| self.scenes.get(&id));
        let mut names: BTreeMap<Handle, String> = BTreeMap::new();
        let mut seen: Vec<SeenEntity> = Vec::new();
        let mut drafts: Vec<Draft> = Vec::new();
        let mut numeric: BTreeMap<String, f64> = BTreeMap::new();
        let place = self
            .where_view(s, pid, here)
            .ok_or_else(|| ControlError::Observation("no place".into()))?;
        // Nobody looks at the stores in a fight.
        let stores = if run.is_some_and(|r| r.scene.fight_live()) {
            Vec::new()
        } else {
            self.stores_view(s, pid, here)
        };
        // Whom he fights: his rows stand before those of all others who are near.
        let mut foe: Option<ActorId> = None;
        let (tick_mode, me_view, kind, fight) = match run {
            Some(run) => {
                let sc = &run.scene;
                let actor = sc.actors.get(&me);
                // Seen (w3 3.6.7 `perceived`): the viewer's percepts folded by source in order of
                // first occurrence; the bearing is that of the first percept of the best channel
                // (Sight > Touch > Hearing > felt at a distance > Smell), the sight level the
                // highest one. So who has no eyes has the people round him too.
                let mut order: Vec<PerceptSource> = Vec::new();
                let mut best: BTreeMap<PerceptSource, (u8, SightLevel, BearingKey)> =
                    BTreeMap::new();
                let mut gestures: BTreeMap<ActorId, GestureKind> = BTreeMap::new();
                for q in run.percepts.get(&me).map(|v| v.as_slice()).unwrap_or(&[]) {
                    if let PerceptSource::Actor(a) = q.src {
                        let made = q
                            .what
                            .iter()
                            .find_map(|w| GestureKind::from_key(w.as_str()));
                        if let Some(g) = made {
                            gestures.insert(a, g);
                        }
                    }
                    let (via, sight) = match q.level {
                        PerceptLevel::Sight(l) if l != SightLevel::None => (0u8, l),
                        PerceptLevel::Touch(_) => (1, SightLevel::None),
                        PerceptLevel::Hearing(h) if h != HearLevel::None => (2, SightLevel::None),
                        PerceptLevel::Vibration(v) if v != VibrationLevel::None => {
                            (3, SightLevel::None)
                        }
                        PerceptLevel::Smell(v) if v != SmellLevel::None => (4, SightLevel::None),
                        _ => continue,
                    };
                    match best.get_mut(&q.src) {
                        Some(e) => {
                            if via < e.0 {
                                e.0 = via;
                                e.2 = q.bearing;
                            }
                            e.1 = e.1.max(sight);
                        }
                        None => {
                            order.push(q.src);
                            best.insert(q.src, (via, sight, q.bearing));
                        }
                    }
                }
                // In-reach fallback (w3 3.6.7 `noticed`): in a live fight, every living enemy
                // within the viewer's reach that he does not perceive gets a touch (within arm's
                // reach) or hearing line, with no sight and the true relative bearing. Order:
                // perceived first, then fallbacks by id.
                if sc.fight_live() {
                    for (foe, touch) in crate::scene::fallback_targets(sc, me) {
                        let src = PerceptSource::Actor(foe);
                        if best.contains_key(&src) {
                            continue;
                        }
                        let bearing = crate::scene::rel_bearing(sc, me, foe);
                        order.push(src);
                        best.insert(src, (if touch { 1 } else { 2 }, SightLevel::None, bearing));
                    }
                }
                for src in order {
                    let Some(&(_, level, bearing)) = best.get(&src) else {
                        continue;
                    };
                    match src {
                        PerceptSource::Actor(a) if a != me => {
                            let distance = sc.dist(me, a).map(stage::dist_band);
                            let (who, name, kind) = match a.person() {
                                Some(op) => {
                                    let (r, n) = self.person_ref(s, pid, op);
                                    (
                                        r,
                                        if level >= SightLevel::Face { n } else { None },
                                        EntityKind::Person,
                                    )
                                }
                                None => (
                                    EntityRef::Stranger(Handle(s.handle(HKey::Actor(a)))),
                                    None,
                                    EntityKind::Beast,
                                ),
                            };
                            if let (EntityRef::Known(h), Some(n)) = (&who, &name) {
                                names.insert(*h, n.clone());
                            }
                            if let (Some(d), true) = (
                                sc.dist(me, a),
                                self.cfg.detail == ObservationDetail::Numeric,
                            ) {
                                numeric.insert(format!("dist.{}", seen.len()), d);
                            }
                            // Body signs only by eye (w3 3.6.8): a touched or heard person shows none.
                            let signs = if level > SightLevel::None {
                                self.signs_seen(a, level, sc.actors.get(&a))
                            } else {
                                Vec::new()
                            };
                            seen.push(SeenEntity {
                                who,
                                kind,
                                level,
                                bearing: Some(bearing),
                                distance,
                                signs,
                                name,
                                thing: None,
                                what: a
                                    .creature()
                                    .and_then(|b| self.st.creatures.get(b))
                                    .filter(|_| level >= SightLevel::Figure)
                                    .and_then(|b| SpecKey::new(&b.name).ok()),
                                side_sign: None,
                                gesture: gestures.get(&a).copied(),
                            });
                        }
                        PerceptSource::Item(it) => {
                            let what = sc.items.get(&it).and_then(|x| {
                                we_contracts::keys::SpecKey::new(x.spec.as_str()).ok()
                            });
                            seen.push(SeenEntity {
                                who: EntityRef::Thing(Handle(s.handle(HKey::Item(it)))),
                                kind: EntityKind::Thing,
                                level,
                                bearing: Some(bearing),
                                distance: None,
                                signs: self.st.items.get(it).map_or_else(Vec::new, |x| {
                                    we_contracts::body::visible_at(
                                        &self.matter_signs(pid, x),
                                        we_contracts::body::ViewRange::of_sight(level),
                                    )
                                }),
                                name: None,
                                thing: Some(ThingClass::Item),
                                what,
                                side_sign: None,
                                gesture: None,
                            });
                        }
                        _ => {}
                    }
                }
                let fight = sc.fight_live();
                foe = main_foe(sc, me).filter(|_| fight);
                if fight {
                    // Fight rows: the options of the fight itself (we-fight options), the target
                    // turned into a handle of the viewer; the nearest target first per key.
                    let mut opts = crate::scene::fight_options(sc, me);
                    opts.sort_by(|a, b| {
                        let da = a.1.and_then(|t| sc.dist(me, t)).unwrap_or(f64::INFINITY);
                        let db = b.1.and_then(|t| sc.dist(me, t)).unwrap_or(f64::INFINITY);
                        let other = |t: Option<ActorId>| foe.is_some() && t != foe;
                        a.0.cmp(&b.0)
                            .then(other(a.1).cmp(&other(b.1)))
                            .then(da.total_cmp(&db))
                            .then(a.1.cmp(&b.1))
                    });
                    // Whom he has hold of already he does not grab anew.
                    let has_hold = |t: ActorId| {
                        sc.fight.as_ref().is_some_and(|f| {
                            f.grabbed.get(&me).is_some_and(|g| {
                                g.target == t && g.what == we_contracts::scales::GrabWhat::Body
                            })
                        })
                    };
                    // What else than a person a move can be aimed at. The menu names a thing only when it is the
                    // one the move would take by itself.
                    let all = we_links::fight::options_of(sc, me);
                    let hurt =
                        actor.is_some_and(|a| a.wounds().iter().any(|x| x.bleed_ml_min > 0.0));
                    let mut seen_keys: Vec<(String, Option<ActorId>)> = Vec::new();
                    for (key, foe) in opts {
                        if key == "grab" && foe.is_some_and(has_hold) {
                            continue;
                        }
                        // His own wound comes before that of another.
                        let own = hurt && matches!(key.as_str(), "bandage" | "tourniquet");
                        let foe = foe.filter(|_| !own);
                        // Whom he goes for is his choice: a row for each. Of all other moves only the nearest target.
                        let each = matches!(key.as_str(), "strike" | "approach" | "grab" | "shove");
                        let row = (key.clone(), foe.filter(|_| each));
                        if seen_keys.contains(&row) {
                            continue;
                        }
                        seen_keys.push(row);
                        let my_side = actor.and_then(|a| a.side);
                        let care = matches!(key.as_str(), "bandage" | "tourniquet");
                        let mut thing: Option<ItemId> = None;
                        if foe.is_none() {
                            let of_key: Vec<_> =
                                all.iter().filter(|o| o.key.key() == key).collect();
                            let bare = of_key.iter().any(|o| o.target.is_none());
                            if !bare {
                                let [one] = of_key.as_slice() else {
                                    // Which of them he means the move cannot say: it would come to nothing.
                                    continue;
                                };
                                if let Some(TargetRef::Item(i)) = &one.target {
                                    thing = Some(*i);
                                }
                            }
                            // Without a name the care of a wound is that of his own.
                            if care && !hurt {
                                continue;
                            }
                        }
                        let (target, target_kind) = match foe {
                            None if care => (Some(EntityRef::Me), TargetKind::None),
                            None if thing.is_some() => (
                                thing.map(|i| EntityRef::Thing(Handle(s.handle(HKey::Item(i))))),
                                TargetKind::Item,
                            ),
                            Some(f) if f != me => {
                                let ally = sc
                                    .actors
                                    .get(&f)
                                    .is_some_and(|x| x.side == my_side && my_side.is_some());
                                let r = match f.person() {
                                    Some(op) => self.person_ref(s, pid, op).0,
                                    None => EntityRef::Stranger(Handle(s.handle(HKey::Actor(f)))),
                                };
                                (
                                    Some(r),
                                    if ally {
                                        TargetKind::AllyUp
                                    } else {
                                        TargetKind::Enemy
                                    },
                                )
                            }
                            _ => (None, TargetKind::None),
                        };
                        drafts.push(Draft {
                            verb: key.clone(),
                            class: move_class(false, Some(&key), None),
                            target,
                            target_kind,
                            cost: CostClass::Moments,
                            urgent: care && foe.is_none(),
                            kind: MenuKind::Fight {
                                key: key.clone(),
                                target: foe.filter(|f| *f != me),
                            },
                        });
                    }
                }
                for o in self.links.offers(sc, me) {
                    let verb = crate::scene::kind_code(&o.action);
                    let (target, target_kind) = match &o.target {
                        Target::Actor(a) if *a != me => match a.person() {
                            Some(op) => (Some(self.person_ref(s, pid, op).0), TargetKind::Person),
                            None => (
                                Some(EntityRef::Stranger(Handle(s.handle(HKey::Actor(*a))))),
                                TargetKind::Person,
                            ),
                        },
                        Target::Item(it) => (
                            Some(EntityRef::Thing(Handle(s.handle(HKey::Item(*it))))),
                            TargetKind::Item,
                        ),
                        Target::Place(pl) => (
                            Some(EntityRef::Place(Handle(s.handle(HKey::Place(*pl))))),
                            TargetKind::Place,
                        ),
                        Target::Myself | Target::Actor(_) => {
                            (Some(EntityRef::Me), TargetKind::None)
                        }
                        Target::House => (None, TargetKind::House),
                        Target::Grass => (None, TargetKind::Grass),
                        Target::Fire(_) => (None, TargetKind::Fire),
                        _ => (None, TargetKind::None),
                    };
                    // The menu of a fight keeps what is of use in it: arms into the hand, a hand on a wound, words.
                    let class = match o.action {
                        we_links::ActionId::Draw if !of_use_in_a_fight(sc, &o.target) => {
                            MoveClass::Other
                        }
                        we_links::ActionId::Draw | we_links::ActionId::PressWound => {
                            MoveClass::Action
                        }
                        a if crate::scene::link_words(a).is_some() => MoveClass::Speech,
                        _ => move_class(false, None, Some(&verb)),
                    };
                    let own_wound = o.action == we_links::ActionId::PressWound
                        && matches!(&o.target, Target::Myself);
                    drafts.push(Draft {
                        verb,
                        class,
                        target,
                        target_kind,
                        cost: CostClass::Moments,
                        urgent: own_wound,
                        kind: MenuKind::Link {
                            action: o.action,
                            target: o.target.clone(),
                        },
                    });
                }
                if fight || self.bleeds(pid) {
                    drafts.extend(self.help_draft());
                }
                if !fight {
                    drafts.extend(self.dress_drafts(s, pid, run));
                }
                if let Some((g, _)) = self.place_of(pid) {
                    let mut ways = self.ways_out(pid, g, run.spec.place);
                    // The way his foe got out by is the pursuit, and stands first.
                    ways.sort_by_key(|to| run.after != Some(*to));
                    for to in ways {
                        let after = run.after == Some(to);
                        let verb = if after { PURSUE } else { "leave" };
                        drafts.push(Draft {
                            verb: verb.into(),
                            class: MoveClass::Leave,
                            target: Some(EntityRef::Place(Handle(s.handle(HKey::Place(to))))),
                            target_kind: TargetKind::Place,
                            cost: CostClass::Moments,
                            urgent: false,
                            kind: MenuKind::Leave { to },
                        });
                    }
                    drafts.extend(self.door_drafts(s, pid, g, run.spec.place));
                }
                (
                    TickMode::Scene {
                        step: run.spec.step,
                    },
                    self.self_view(s, pid, actor, run.spec.step_seconds())?,
                    run.spec.kind,
                    fight,
                )
            }
            None => {
                let site = p.core.site;
                let (st, or, now) = (&self.st, &self.or, self.st.now);
                let view = we_sim::senses::view_of(st, or, pid, here, now);
                let lux = view.as_ref().and_then(|v| v.light(st, or));
                let apart = view.as_ref().map(|v| v.dist_m);
                // The living first, then the dead, by id. A dead one is seen by the remains that lie here; only
                // who died in a scene that still runs has his body on him.
                let mut there: Vec<(bool, PersonId, we_sim::senses::Noticed, Option<ItemId>)> =
                    Vec::new();
                // Whose blood he smells, seen or not.
                let mut blood: std::collections::BTreeSet<PersonId> = Default::default();
                if let Some(view) = &view {
                    for (dead, o, how) in self.people_noticed(view, lux) {
                        there.push((dead, o, how, None));
                        let body = self.st.people.get(o).and_then(|x| x.body.as_ref());
                        if how.smelt == SmellLevel::Clear && body.is_some_and(|b| b.bleeds()) {
                            blood.insert(o);
                        }
                    }
                    for (o, item) in we_sim::remains::dead_at(&self.st, here) {
                        // Who is buried or covered is not seen.
                        if self.st.items.get(item).is_none_or(|it| it.hidden) {
                            continue;
                        }
                        let how = we_sim::senses::notice(st, or, view, lux, o, true);
                        if how.any() {
                            there.push((true, o, how, Some(item)));
                        }
                    }
                }
                there.sort_by_key(|x| (x.0, x.1, x.3));
                there.truncate(SEEN_MAX);
                let mut shown: Vec<(PersonId, EntityRef)> = Vec::new();
                // Those of them who are seen or smelt bleeding, or seen lying still.
                let mut in_need: Vec<PersonId> = Vec::new();
                let mut bodies: Vec<ItemId> = Vec::new();
                for (dead, o, how, laid) in there {
                    let level = how.seen;
                    let (who, name) = self.noticed_ref(s, pid, o, how);
                    // A name needs a face, as in a scene.
                    let name = name.filter(|_| level >= SightLevel::Face);
                    if !dead {
                        shown.push((o, who));
                    }
                    let signs = match laid {
                        Some(item) => {
                            bodies.push(item);
                            drafts.extend(self.bury_draft(pid, item, who));
                            self.remains_signs(pid, item, here, site, level)
                        }
                        None => self.signs_seen(ActorId::Person(o), level, None),
                    };
                    if !dead
                        && (blood.contains(&o)
                            || signs.iter().any(|v| {
                                use we_contracts::body::VisibleSign as V;
                                matches!(v, V::Blood | V::BloodOn(_) | V::Still)
                            }))
                    {
                        in_need.push(o);
                    }
                    // Bones have no face to know him by.
                    let bare = signs.contains(&we_contracts::body::VisibleSign::Bones);
                    let name = name.filter(|_| !(laid.is_some() && bare));
                    if let (EntityRef::Known(h), Some(n)) = (&who, &name) {
                        names.insert(*h, n.clone());
                    }
                    let gesture = self.gesture_shown(o);
                    seen.push(SeenEntity {
                        who,
                        kind: EntityKind::Person,
                        level,
                        bearing: None,
                        distance: apart.map(stage::dist_band),
                        signs,
                        name,
                        thing: None,
                        what: None,
                        side_sign: None,
                        gesture,
                    });
                }
                if let Some(view) = &view {
                    for (beast, row) in self.beasts_seen(s, site, here, view, lux) {
                        seen.push(beast);
                        drafts.extend(row);
                    }
                    seen.extend(self.things_seen(s, pid, here, view, lux, &bodies));
                    let burning = self.burning_places(s, here, site, &view.senses);
                    // A room on fire hides the fire that somebody lit in it.
                    let small = self.fires_seen(s, here, &view.senses, lux, apart);
                    seen.extend(small.filter(|f| burning.iter().all(|b| b.who != f.who)));
                    seen.extend(burning);
                }
                let mine = self.self_view(s, pid, None, 60.0)?;
                drafts.extend(self.care_drafts(s, pid));
                let mut wares: Vec<Draft> = Vec::new();
                let me_a = we_core::id::ActorId::Person(pid);
                for (verb, verdict) in we_sim::action::menu(&self.st, &self.or, pid) {
                    // Food is named by its handle. What he has in the hand he can eat whatever his larder holds, and
                    // which wares he can pay is asked ware by ware.
                    if matches!(verb, "eat" | "cook" | "buy") {
                        let open = verdict.ok || verb == "buy";
                        let shelves: &[StoreView] = if open { &stores } else { &[] };
                        let cost = verdict.cost.as_ref().map_or(CostClass::Minutes, |c| {
                            stage::cost_class(f64::from(c.minutes))
                        });
                        let mut rows =
                            self.food_drafts(s, pid, here, verb, cost, shelves, &mine.held);
                        if !rows.is_empty() {
                            // The other wares stand last of their kind: a menu is short.
                            wares.extend(rows.drain(1..));
                            if verb == "buy" {
                                // Who stands before a stall that sells is there to buy.
                                drafts.splice(0..0, rows);
                            } else {
                                drafts.extend(rows);
                            }
                            continue;
                        }
                        // The food of his home is at home: from elsewhere he neither eats nor cooks it.
                        let home = stores.iter().any(|w| w.whose == StoreOf::Home);
                        if !home && verb != "buy" {
                            continue;
                        }
                    }
                    // Moving between places is offered per exit below, with its target. The care of his wounds has rows
                    // of its own, and alcohol needs its real thing at hand.
                    // To wait has its own row.
                    if !verdict.ok
                        || verb == "wait"
                        || !done_in_daily(verb)
                        || matches!(verb, "bandage" | "tourniquet" | we_sim::action::PRESS)
                        || move_class(false, None, Some(verb)) == MoveClass::Leave
                        || (verb == "drink_alcohol"
                            && !we_sim::ports::has_alcoholic_drink(
                                &self.st,
                                &self.or,
                                me_a,
                                self.st.now,
                            ))
                    {
                        continue;
                    }
                    let minutes = verdict.cost.as_ref().map_or(0.0, |c| f64::from(c.minutes));
                    drafts.push(Draft {
                        verb: verb.to_string(),
                        class: move_class(false, None, Some(verb)),
                        target: None,
                        target_kind: TargetKind::None,
                        cost: stage::cost_class(minutes),
                        urgent: false,
                        kind: MenuKind::World {
                            verb: verb.to_string(),
                            target: None,
                        },
                    });
                }
                // What he can do to somebody he sees: go up to him and speak, care for him when he bleeds or lies still,
                // hide from him, wrestle with him, let him go. A lie has no row: it is told by words.
                let holds = self.st.marks.holding(me);
                // First whom he has fought: the menu keeps the first of a kind.
                let fought: std::collections::BTreeSet<ActorId> = self
                    .st
                    .attacks
                    .iter()
                    .filter_map(|r| match (r.attacker(), r.defender()) {
                        (a, b) if a == me => Some(b),
                        (a, b) if b == me => Some(a),
                        _ => None,
                    })
                    .collect();
                shown.sort_by_key(|(o, _)| !fought.contains(&ActorId::Person(*o)));
                let near = shown.clone();
                for (o, who) in shown {
                    let other = ActorId::Person(o);
                    let mut talks = false;
                    for verb in [
                        "talk", "meet", "bandage", "press", "tend", "hide", "wrestle", "release",
                    ] {
                        if verb == "release" && !holds.contains(&other) {
                            continue;
                        }
                        // Whom he can speak to as to one he knows he need not get to know first.
                        if verb == "meet" && talks {
                            continue;
                        }
                        let care = matches!(verb, "bandage" | "press" | "tend");
                        if care && !in_need.contains(&o)
                            || verb == "bandage"
                                && !we_sim::ports::has_bandage_in_reach(&self.st, me, self.st.now)
                        {
                            continue;
                        }
                        if care {
                            let class = move_class(false, None, Some(verb));
                            drafts.extend(self.care_draft(pid, verb, Some((other, who))).map(
                                |d| Draft {
                                    class,
                                    urgent: false,
                                    ..d
                                },
                            ));
                            continue;
                        }
                        let to = (who, TargetRef::Actor(other));
                        if let Some(d) = self.verb_draft(pid, verb, to, TargetKind::Person) {
                            talks |= verb == "talk";
                            drafts.push(d);
                        }
                    }
                }
                let things: Vec<ItemId> = seen
                    .iter()
                    .filter_map(|e| match e.who {
                        EntityRef::Thing(h) => match s.resolve(h.0) {
                            Some(HKey::Item(i)) => Some(i),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect();
                drafts.extend(self.item_drafts(s, pid, &mine.held, &things));
                // The place has its name before a row can name its house.
                s.handle(HKey::Place(here));
                drafts.extend(self.act_drafts(s, pid, &near, &mine.held, &things));
                if let Some((g, _)) = self.place_of(pid) {
                    // Neither a prisoner nor who is held fast walks out.
                    let free = !we_sim::law::in_custody(&self.st, pid)
                        && we_sim::marks::held_fast(&self.st, pid, self.st.now).is_none();
                    if free {
                        for to in self.roads_out(pid, g, here) {
                            // The door he cannot open is no way out.
                            if self.or.barred(&self.st, pid, here, to) {
                                continue;
                            }
                            drafts.push(Draft {
                                verb: "go".into(),
                                class: MoveClass::Leave,
                                target: Some(EntityRef::Place(Handle(s.handle(HKey::Place(to))))),
                                target_kind: TargetKind::Place,
                                cost: CostClass::Minutes,
                                urgent: false,
                                kind: MenuKind::Go { to },
                            });
                        }
                    }
                    drafts.extend(self.door_drafts(s, pid, g, here));
                }
                for (to, minutes) in we_sim::action::journeys(&self.st, &self.or, pid) {
                    let h = Handle(s.handle(HKey::Site(to)));
                    if let Some(n) = self.st.sites.get(to).and_then(|x| x.name.clone()) {
                        names.insert(h, n);
                    }
                    drafts.push(Draft {
                        verb: "travel".into(),
                        class: MoveClass::Leave,
                        // `EntityRef::Place` is a place or a settlement.
                        target: Some(EntityRef::Place(h)),
                        target_kind: TargetKind::Place,
                        cost: stage::cost_class(f64::from(minutes)),
                        urgent: false,
                        kind: MenuKind::Travel { to },
                    });
                }
                drafts.extend(wares);
                drafts.extend(self.shop_drafts(pid));
                (TickMode::Daily, mine, SceneKind::Daily, false)
            }
        };
        // Heard: the speaker becomes a handle of this listener.
        let raw = s.inbox.heard.clone();
        // Who spoke the row of the same number, for the engine.
        let speakers: Vec<Option<ActorId>> = raw.iter().map(|h| h.from).collect();
        let mut heard: Vec<HeardItem> = Vec::with_capacity(raw.len());
        for h in raw {
            let mut item = h.item;
            let ago = self.st.now.since(h.at).as_minutes_floor();
            item.ago_min = u32::try_from(ago).ok().filter(|m| *m > 0);
            if let Some(a) = h.from {
                let door = run.is_some_and(|r| r.at_door.contains_key(&a));
                let (r, n) = self.sound_ref(s, pid, a, item.level, door);
                if let (Some(EntityRef::Known(hd)), Some(n)) = (&r, n) {
                    names.insert(*hd, n);
                }
                item.from = r;
            }
            heard.push(item);
        }
        let noise = |level: HearLevel, sound: SoundKind, bearing: Option<BearingKey>| HeardItem {
            from: None,
            level,
            act: None,
            text: None,
            lang: None,
            sound: Some(sound),
            bearing,
            volume: None,
            to_me: false,
            ago_min: None,
            channel: None,
        };
        // The start of the rain is in the inbox already.
        let told = |heard: &[HeardItem], k: SoundKind| heard.iter().any(|h| h.sound == Some(k));
        if self.rain_heard(pid, p.core.site) && !told(&heard, SoundKind::Rain) {
            heard.push(noise(HearLevel::Noise, SoundKind::Rain, None));
        }
        // What a hazard gives to his senses, in a scene and out of it: one row of a kind.
        let mut tremors: Vec<FeltItem> = Vec::new();
        for q in self.hazard_percepts(pid, here) {
            let handle = match q.src {
                PerceptSource::Transient(n) => HKey::Cue(n),
                _ => continue,
            };
            match cue_row(&q) {
                Some(CueRow::Heard(k)) if !told(&heard, k) => {
                    heard.push(noise(HearLevel::Noise, k, Some(q.bearing)));
                }
                Some(CueRow::Felt(kind)) if !tremors.iter().any(|f| f.kind == kind) => {
                    tremors.push(FeltItem {
                        kind,
                        from: None,
                        part: None,
                        strength: None,
                        bearing: Some(q.bearing),
                    });
                }
                Some(CueRow::Seen(class)) => seen.push(SeenEntity {
                    who: EntityRef::Thing(Handle(s.handle(handle))),
                    kind: EntityKind::Thing,
                    level: SightLevel::Figure,
                    bearing: Some(q.bearing),
                    distance: None,
                    signs: Vec::new(),
                    name: None,
                    thing: Some(class),
                    what: None,
                    side_sign: None,
                    gesture: None,
                }),
                _ => {}
            }
        }
        // The state of a hold as both feel it: whose hands are on him, and whom he has hold of himself.
        let mut results = s.inbox.results.clone();
        let mut hold_facts: Vec<(&'static str, EntityRef)> = Vec::new();
        let mut held_by: Vec<ActorId> = Vec::new();
        let mut holding: Vec<ActorId> = Vec::new();
        match run {
            Some(run) => {
                for (h, g) in run.scene.fight.iter().flat_map(|f| &f.grabbed) {
                    if g.what != we_contracts::scales::GrabWhat::Body {
                        continue;
                    }
                    if g.target == me {
                        held_by.push(*h);
                    } else if *h == me {
                        holding.push(g.target);
                    }
                }
            }
            None => {
                held_by = self.st.marks.held_by(me);
                holding = self.st.marks.holding(me);
            }
        }
        for h in &held_by {
            hold_facts.push(("hold.held_by", self.actor_ref(s, pid, *h).0));
        }
        for t in &holding {
            hold_facts.push(("hold.holding", self.actor_ref(s, pid, *t).0));
        }
        for (verb, on) in [("hold.held", &held_by), ("hold.holding", &holding)] {
            if let (false, Ok(verb)) = (on.is_empty(), VerbKey::new(verb)) {
                results.push(we_contracts::control::OutcomeView {
                    verb,
                    feel: we_contracts::scales::Feel::Going,
                    degree: None,
                    refusal: None,
                    issues: Vec::new(),
                });
            }
        }
        // Felt: what the inbox holds; the fires of the moment, read from its percepts, so that they are not
        // repeated once the fire is out; in the daily mode the hands on him.
        let mut felt = s.inbox.felt.clone();
        felt.extend(tremors);
        if let Some(run) = run {
            let mut crackle: Option<(HearLevel, BearingKey)> = None;
            let mut smoke: Option<(SmellLevel, BearingKey)> = None;
            for q in run.percepts.get(&me).map(|v| v.as_slice()).unwrap_or(&[]) {
                if !matches!(q.src, PerceptSource::Transient(n) if n >= we_links::fire::FIRE_SRC_BASE)
                {
                    continue;
                }
                // Of each kind the strongest one.
                match q.level {
                    PerceptLevel::Hearing(l)
                        if l != HearLevel::None && crackle.is_none_or(|(b, _)| l > b) =>
                    {
                        crackle = Some((l, q.bearing));
                    }
                    PerceptLevel::Smell(l)
                        if l != SmellLevel::None && smoke.is_none_or(|(b, _)| l > b) =>
                    {
                        smoke = Some((l, q.bearing));
                    }
                    _ => {}
                }
            }
            if let Some((level, bearing)) = crackle {
                heard.push(noise(level, SoundKind::Fire, Some(bearing)));
            }
            if let Some((_, bearing)) = smoke {
                felt.push(FeltItem {
                    kind: FeltKind::Smoke,
                    from: None,
                    part: None,
                    strength: None,
                    bearing: Some(bearing),
                });
            }
        } else {
            let touch = |kind: FeltKind, from: Option<EntityRef>| FeltItem {
                kind,
                from,
                part: None,
                strength: None,
                bearing: None,
            };
            for h in self.st.marks.held_by(me) {
                let who = self.actor_ref(s, pid, h).0;
                // The grip itself is in the inbox already, when it began just now.
                felt.retain(|f| f.kind != FeltKind::Grab || f.from != Some(who));
                felt.push(touch(FeltKind::Grab, Some(who)));
            }
            let pushed = self.st.marks.forced.get(&me).is_some_and(|(cause, at)| {
                *cause == we_contracts::scales::ForcedCause::Pushed
                    && self.st.now.since(*at) < Span::minutes(1)
            });
            if pushed {
                felt.push(touch(FeltKind::Push, None));
            }
            let room =
                we_sim::hazards::burning_room(&self.st, &self.or, p.core.site, here, self.st.now);
            let burns = room.is_some()
                || self
                    .fire_seen(here)
                    .is_some_and(|f| f.signs.contains(&we_contracts::body::VisibleSign::Burning));
            if let Some(n) = self.waking_senses(pid).filter(|_| burns) {
                if room.is_some() {
                    felt.push(touch(FeltKind::Heat, None));
                }
                if n.hearing_loss_db.is_some() {
                    heard.push(noise(HearLevel::Noise, SoundKind::Fire, None));
                }
                if n.smell > 0.0 {
                    felt.push(touch(FeltKind::Smoke, None));
                }
            }
        }
        // Who stands or swims in water feels it.
        let water = self
            .graphs
            .get(&p.core.site)
            .and_then(|g| g.place(here))
            .is_some_and(|x| x.medium == we_contracts::scales::PlaceMedium::Water);
        if water {
            felt.push(FeltItem {
                kind: FeltKind::Wet,
                from: None,
                part: None,
                strength: None,
                bearing: None,
            });
        }
        let nose = self.waking_senses(pid);
        if let Some(strength) = nose.and_then(|n| self.rot_smell(pid, here, p.core.site, &n)) {
            felt.push(FeltItem {
                kind: FeltKind::Rot,
                from: None,
                part: None,
                strength: Some(strength),
                bearing: None,
            });
        }
        let ways = if tick_mode == TickMode::Daily {
            WAYS_KEPT
        } else {
            1
        };
        let menu = self.finish_menu(s, kind, fight, ways, foe, &me_view.needs, drafts);
        // Near and far (w3 3.4, s09 3.15 place_view split): within a few steps is near, the rest
        // far; in the daily mode everybody seen shares the room. One entry per entity.
        let mut place = place;
        for e in &seen {
            let near = e
                .distance
                .is_none_or(|d| d <= we_contracts::scales::DistBand::FewSteps);
            let list = if near {
                &mut place.near
            } else {
                &mut place.far
            };
            if !list.contains(&e.who) {
                list.push(e.who);
            }
        }
        // Pending (w3 3.4): speech addressed to the person that awaits an answer, and visitors
        // waiting at the closed door of the scene place.
        let mut pending: Vec<PendingItem> = Vec::new();
        for (h, speaker) in heard.iter().zip(&speakers) {
            let (Some(from), Some(act), true) = (h.from, h.act, h.to_me) else {
                continue;
            };
            if let Some(kind) = stage::pending_kind(act) {
                // What the words asked of him, by the order the scene keeps.
                let asked = run
                    .filter(|_| matches!(kind, PendingKind::Order | PendingKind::Request))
                    .and_then(|r| {
                        we_links::social::orders_for(&r.scene, me)
                            .into_iter()
                            .rev()
                            .find(|o| Some(o.by) == *speaker)
                            .and_then(|o| o.what.clone())
                    });
                let (what, about) = match asked {
                    Some(ask) => self.asked_view(s, pid, &ask),
                    None => (None, None),
                };
                pending.push(PendingItem {
                    kind,
                    from,
                    what,
                    about,
                    text: h.text.clone(),
                });
            }
        }
        if let Some(run) = run {
            for v in run.at_door.keys() {
                // The handle of the knock: it does not betray who he is.
                let Some(from) = self.sound_ref(s, pid, *v, HearLevel::Noise, true).0 else {
                    continue;
                };
                pending.push(PendingItem {
                    kind: PendingKind::Request,
                    from,
                    what: VerbKey::new("open_door").ok(),
                    about: None,
                    text: None,
                });
            }
        }
        // What others offer him and he has not answered.
        for o in self.offers_to(me) {
            let (from, name) = self.actor_ref(s, pid, o.from);
            if let (EntityRef::Known(h), Some(n)) = (&from, name) {
                names.insert(*h, n);
            }
            let (kind, about, text) = match &o.ask {
                Ask::Things(f) => {
                    let (thing, text) = self.offer_terms(p.core.site, f);
                    let about = thing.map(|i| EntityRef::Thing(Handle(s.handle(HKey::Item(i)))));
                    (PendingKind::Offer, about, text)
                }
                Ask::Talk { .. } => (PendingKind::Proposal, None, None),
                Ask::Job(post) => (PendingKind::Offer, None, Some(post.job.occupation.clone())),
            };
            pending.push(PendingItem {
                kind,
                from,
                what: VerbKey::new(o.cls.as_str()).ok(),
                about,
                text: text.map(SpeechText),
            });
        }
        let clock = self.st.clock_of(pid);
        // Whom the news name he knows by name here too.
        for row in &s.news {
            let (NewsKind::Came {
                who: EntityRef::Known(h),
            }
            | NewsKind::Left {
                who: EntityRef::Known(h),
            }) = &row.what
            else {
                continue;
            };
            if let Some(HKey::Actor(ActorId::Person(o))) = s.resolve(h.0) {
                if let Some(n) = self.st.people.get(o).and_then(|p| p.core.name.clone()) {
                    names.insert(*h, n);
                }
            }
        }
        let news = s
            .news
            .iter()
            .map(|row| NewsItem {
                days_ago: u32::try_from((lt.day.0 - clock.local(row.at).day.0).max(0))
                    .unwrap_or(u32::MAX),
                what: row.what.clone(),
            })
            .collect();
        let at_war = self
            .st
            .sites
            .get(p.core.site)
            .and_then(|x| x.polity_now.as_ref())
            .is_some_and(|n| !n.wars.is_empty());
        let lived = self.lived_view(s);
        let mut knowledge = self.knowledge_view(s, pid, names)?;
        for (key, who) in hold_facts {
            knowledge.facts.push(we_contracts::control::KnownFact {
                topic: we_contracts::scales::MemoryTopic::Myself,
                key: TopicKey::new(key)
                    .map_err(|e| ControlError::Observation(format!("fact key: {e:?}")))?,
                value: FactValue::Entity(who),
                about: Some(who),
                source: we_contracts::scales::MemorySource::Seen,
                confidence: we_contracts::scales::Band3::High,
            });
        }
        let numeric = (self.cfg.detail == ObservationDetail::Numeric)
            .then_some(NumericDetail { values: numeric });
        Ok(Observation {
            tick: ObsTick {
                n: s.tick,
                mode: tick_mode,
            },
            time,
            me: me_view,
            place,
            seen,
            heard,
            felt,
            results,
            knowledge,
            pending,
            at_war,
            news,
            lived,
            stores,
            menu,
            // Free act frames: in the daily mode and in a scene outside a live fight (w3 3.12
            // step 4 "free act"); in a fight those that are moves of it, so that what he may name to begin
            // one he may name to go on with it.
            classes: if fight {
                let all = self.acts.classes.iter();
                all.filter(|k| is_fight_move(k)).cloned().collect()
            } else {
                self.acts.classes.clone()
            },
            numeric,
        })
    }

    /// What an order or a request asks of its hearer: the verb, and the thing, the person or the place it is
    /// done to.
    fn asked_view(
        &self,
        s: &mut Session,
        pid: PersonId,
        ask: &we_links::social::AskedAct,
    ) -> (Option<VerbKey>, Option<EntityRef>) {
        use we_links::social::AskedAct;
        match ask {
            AskedAct::Leave { to } => (
                VerbKey::new("leave").ok(),
                Some(EntityRef::Place(Handle(s.handle(HKey::Place(*to))))),
            ),
            AskedAct::Link { action, target } => {
                let about = match target {
                    Target::Myself => Some(EntityRef::Me),
                    Target::Actor(a) if *a == ActorId::Person(pid) => Some(EntityRef::Me),
                    Target::Actor(a) => Some(self.actor_ref(s, pid, *a).0),
                    Target::Item(i) => Some(EntityRef::Thing(Handle(s.handle(HKey::Item(*i))))),
                    Target::Place(to) => Some(EntityRef::Place(Handle(s.handle(HKey::Place(*to))))),
                    _ => None,
                };
                (VerbKey::new(crate::scene::kind_code(action)).ok(), about)
            }
        }
    }

    /// The thing of an offer and what is said aloud of its terms: so many of a good and their price, or the
    /// price of a thing.
    fn offer_terms(
        &self,
        site: SiteId,
        f: &we_acts_social::things::XFrame,
    ) -> (Option<ItemId>, Option<String>) {
        use we_acts_social::things::{XCls, XEnt};
        let thing = f.patient.iter().find_map(|e| match e {
            XEnt::Item(i) => Some(*i),
            _ => None,
        });
        if thing.is_some() {
            // With a thing the amount is its price.
            return (thing, f.amount.map(|price| price.to_string()));
        }
        let good = f.patient.iter().find_map(|e| match e {
            XEnt::Counted(g) => Some(g),
            _ => None,
        });
        let text = match (good, f.amount) {
            (Some(g), Some(n)) => {
                let price = matches!(f.cls, XCls::Buy | XCls::Sell)
                    .then(|| self.price_here(site, g))
                    .flatten();
                Some(match price {
                    Some(each) => {
                        format!("{n} {} / {}", g.as_str(), u64::from(n) * u64::from(each))
                    }
                    None => format!("{n} {}", g.as_str()),
                })
            }
            // Money.
            (None, Some(n)) => Some(n.to_string()),
            _ => None,
        };
        (None, text)
    }

    /// The date of a site by the year of this world, or why the calendar cannot tell it, and the latitude
    /// of the site; None for an unknown site.
    pub(crate) fn local_date(
        &self,
        site: we_core::id::SiteId,
    ) -> Option<(Result<stage::LocalDate, String>, f64)> {
        let s = self.st.sites.get(site)?;
        let date = match self.or.model.as_ref() {
            Some(m) => stage::LocalDate::of_planet(m, self.st.epoch, s.lon, self.st.now)
                .map_err(|e| e.to_string()),
            None => Ok(stage::LocalDate::of_bare(&self.or.bare, self.st.now)),
        };
        Some((date, s.lat))
    }

    /// Records that the person of a session decides in a light nobody knows (a gap, once per
    /// site), at a place whose size nobody knows (`world.place.area`: he sees nobody there), or without a date because the calendar of the planet cannot tell it (`world.calendar`).
    /// It belongs to the applied decision (`apply_intent`, `wait_inner`, `defer_inner`),
    /// which the live run and the replay both execute; looking is not an input of the log, so
    /// `build_observation` must not change the world. For the same reason it stores here what he has seen: the matter
    /// near him as the laws have it now, which the observation told him by the same steps and kept nowhere.
    pub(crate) fn note_unknown_light(&mut self, c: ControllerId) {
        let person = self.sessions.get(&c).map(|s| s.person);
        if let Some(p) = person {
            self.bring_near(p, self.st.now);
        }
        let site = person
            .and_then(|p| self.st.people.get(p))
            .map(|p| p.core.site);
        if let Some(site) = site.filter(|x| self.lux_of(*x, self.st.now).is_none()) {
            self.gap(LUX_GAP, format!("{site:?}: light unknown, shown as dark"));
        }
        let unmeasured = person
            .filter(|p| {
                self.st
                    .people
                    .get(*p)
                    .is_some_and(|x| x.scene_held.is_none())
            })
            .and_then(|p| self.place_of(p))
            .filter(|(g, here)| g.apart_m(*here).is_none())
            .map(|(_, here)| here);
        if let Some(here) = unmeasured {
            self.gap("world.place.area", format!("{here:?}"));
        }
        if let Some((Err(e), _)) = site.and_then(|x| self.local_date(x)) {
            self.gap("world.calendar", e);
        }
    }
}
