//! The wild animals about a place: who they are in an hour of the world, how one gets into a scene and how it goes.
//! Scene, hunt, fight and the daily view ask here, so all of them meet the same animals.

use super::*;
use we_acts_material::land;
use we_contracts::actions::TargetRef;
use we_contracts::animals::{AnimalCard, SEARCH_KM_H};
use we_contracts::keys::SpecKey;
use we_contracts::scales::PlaceKind;
use we_core::geo::Xy;
use we_core::id::CreatureId;
use we_core::rng::{dist, Domain, Stream};

/// RNG domain of the animals about a place.
const HUNT: Domain = Domain("acts_material.hunt");
/// An animal of the wild has its number from the draw: this bit keeps it apart from what the world counts from one.
const WILD_BIT: u64 = 1 << 63;
/// Longest search looked through, h.
const SEARCH_MAX_H: f64 = 240.0;

/// \[NEW\] An animal about a place. All of it follows from its number, its species and the country.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Met {
    pub id: CreatureId,
    /// Its kind, by name and card.
    pub name: String,
    pub card: AnimalCard,
    pub kg: f64,
    pub height_m: f64,
    pub age_y: f64,
    /// It eats animals and is empty.
    pub hungry: bool,
    /// Big enough to go for people when it is hungry.
    pub man_eater: bool,
}

/// Whether wild animals can be at a place of this kind.
fn wild_kind(k: PlaceKind) -> bool {
    matches!(
        k,
        PlaceKind::Field | PlaceKind::Forest | PlaceKind::Water | PlaceKind::Pier
    )
}

impl Met {
    pub(crate) fn actor(&self) -> ActorId {
        ActorId::Creature(self.id)
    }
    /// It goes for people now.
    pub(crate) fn attacks(&self) -> bool {
        self.hungry && self.man_eater
    }
    /// How others notice it: a small one is seen from near only and treads softly, by its mass against a person's
    /// \[unverified\].
    pub(crate) fn seen_as(&self) -> we_sim::senses::SeenBody {
        let share = self.kg / we_body::animals::HUMAN_ANCHOR_KG;
        let steps = we_perception::senses::sound::SoundEvent::Footsteps.db_1m();
        we_sim::senses::SeenBody {
            height_m: self.height_m,
            moves: true,
            // Warmer than what is round it.
            warm: self.card.warm >= 0.5,
            steps_db: Some(steps + 10.0 * we_core::math::log10(share.max(1e-6))),
        }
    }
}

/// \[NEW\] How an animal goes out of a scene.
enum BeastEnd {
    /// It is still about the place.
    Stays,
    /// It got away and is not met again in its hour.
    Fled,
    /// It died of `cause`, by the hand of `owner`, at a point of the arena.
    Dead {
        kg: f64,
        /// None = as fat as a mean one.
        fat_kg: Option<f64>,
        owner: Option<ActorId>,
        pos: Option<Xy>,
        cause: String,
    },
}

impl<S: EventStore> Engine<S> {
    /// The store of the land family; None while no such family is registered.
    pub(crate) fn land_store<R>(&self, f: impl FnOnce(&mut land::LandStore) -> R) -> Option<R> {
        let id = we_acts::FamilyId::new(we_acts_material::common::LAND).ok()?;
        Some(self.acts.registry.material_of(&id)?.with_land(f))
    }

    /// An animal of the wild by its number. None = its species does not live there, or its body cannot be built.
    fn beast_of(&self, site: SiteId, name: &str, id: CreatureId) -> Option<Met> {
        // One that people keep has the body it was fed to, and goes for nobody.
        if let Some(b) = self.kept(id) {
            return Some(Met {
                id,
                name: b.sp.clone(),
                card: b.card,
                kg: b.kg(),
                height_m: we_links::creatures::height_m(b.kg()),
                age_y: b.age_d / 365.25,
                hungry: false,
                man_eater: false,
            });
        }
        let card = self
            .st
            .sites
            .get(site)?
            .wild
            .as_ref()?
            .fauna
            .get(name)?
            .card;
        let key = Stream::root(self.seed).domain(HUNT).sub(id.0);
        // Of all ages alike \[unverified\].
        let age_y = key.unit("age") * card.life_y;
        let (sp, body) = we_links::creatures::body_of(self.seed, name, &card, id.0, age_y)?;
        Some(Met {
            id,
            name: name.to_string(),
            card,
            kg: body.kg,
            height_m: we_links::creatures::height_m(body.kg),
            age_y,
            // It is as long empty as full \[NEW\] \[unverified\].
            hungry: sp.predator && key.unit("hungry") < 0.5,
            man_eater: we_links::creatures::man_eater(sp.predator, body.kg),
        })
    }

    /// Whether an animal is out of reach: dead or fled in this hour, or in an open scene.
    fn beast_out(&self, id: CreatureId) -> bool {
        let me = ActorId::Creature(id);
        self.scenes
            .values()
            .any(|r| r.scene.actors.contains_key(&me))
            || self
                .land_store(|x| {
                    x.herd
                        .get(&TargetRef::Actor(me))
                        .is_some_and(|r| r.dead || r.fled)
                })
                .unwrap_or(false)
    }

    /// The animals of one world hour that stand between the shares `from` and `to` of the way a searcher goes in it.
    /// He sees a strip as wide as twice the distance at which a species flees. Their number follows the density of the
    /// country; what was taken there is missing among them (`LandStore::density_now`). `hunters` = only the kinds that hunt.
    fn beasts_of_hour(
        &self,
        (site, place): (SiteId, PlaceId),
        hour: i64,
        (from, to): (f64, f64),
        hunters: bool,
    ) -> Vec<Met> {
        let mut out = Vec::new();
        let kind = self
            .graphs
            .get(&site)
            .and_then(|g| g.place(place))
            .map(|p| p.kind);
        let Some(kind) = kind.filter(|_| to > from) else {
            return out;
        };
        for (name, stock) in self.game_at(site, kind) {
            if hunters && !stock.card.hunts() {
                continue;
            }
            let base = stock.per_km2;
            let here = TargetRef::Place(place);
            let (now, some) = self
                .land_store(|x| {
                    let now = x.density_now(&here, &name, base);
                    (now, x.some_left(&here, &name, &stock))
                })
                .unwrap_or((base, base > 0.0));
            if !some {
                continue;
            }
            let key = Stream::root(self.seed)
                .domain(HUNT)
                .sub((site, place, hour))
                .sub(name.as_str());
            let strip_km2 = 2.0 * stock.card.flee_m() / 1000.0 * SEARCH_KM_H;
            for k in 0..dist::poisson_from_unit(key.unit("n"), base * strip_km2) {
                let one = key.sub(k);
                if !(from..to).contains(&one.unit("where")) || one.unit("left") * base >= now {
                    continue;
                }
                let id = CreatureId(one.u64("id") | WILD_BIT);
                if !self.beast_out(id) {
                    out.extend(self.beast_of(site, &name, id));
                }
            }
        }
        out
    }

    /// \[NEW\] The animals in sight of who stays at an open place in this hour: first who goes for people, then the
    /// heaviest. At a pier the water beside it is looked into by who searches only.
    pub(crate) fn beasts_at(&self, site: SiteId, place: PlaceId) -> Vec<Met> {
        self.in_sight(site, place, false)
    }

    /// The first of `beasts_at` that goes for people: one of a kind that hunts, and none that people keep.
    pub(crate) fn hunter_at(&self, site: SiteId, place: PlaceId) -> Option<Met> {
        let first = self.in_sight(site, place, true).into_iter().next();
        first.filter(Met::attacks)
    }

    fn in_sight(&self, site: SiteId, place: PlaceId, hunters: bool) -> Vec<Met> {
        let side_m = self
            .graphs
            .get(&site)
            .and_then(|g| g.place(place))
            .filter(|p| p.kind != PlaceKind::Pier)
            .and_then(|p| stage::arena_side(p.area_m2));
        let Some(side_m) = side_m else {
            return Vec::new();
        };
        let hour = self.st.now.minute().0.div_euclid(60);
        let share = side_m / 1000.0 / SEARCH_KM_H;
        let mut v = self.beasts_of_hour((site, place), hour, (0.0, share), hunters);
        if !hunters {
            v.extend(self.kept_at(site, place));
        }
        v.sort_by(|a, b| {
            (b.attacks().cmp(&a.attacks()))
                .then(b.kg.total_cmp(&a.kg))
                .then(a.id.cmp(&b.id))
        });
        v
    }

    /// \[NEW\] The animals of people that are at a place, by number.
    pub(crate) fn kept_at(&self, site: SiteId, place: PlaceId) -> Vec<Met> {
        let here = |id: &CreatureId| {
            let at = self
                .st
                .whereabouts
                .place_at(ActorId::Creature(*id), self.st.now);
            at == Some(place) && self.kept(*id).is_some()
        };
        let rows = self
            .st
            .creatures
            .iter()
            .filter(|(_, c)| c.site == site && c.alive);
        rows.filter(|(id, _)| here(id))
            .filter_map(|(id, c)| self.beast_of(site, &c.name, id))
            .collect()
    }

    /// \[NEW\] The animals who searches `hours` around a place from now on comes upon, the heaviest first: those in sight
    /// where he begins, and those on his way.
    pub(crate) fn beasts_met(&self, site: SiteId, place: PlaceId, hours: f64) -> Vec<Met> {
        // Nobody hunts what people keep.
        let mut v = self.beasts_at(site, place);
        v.retain(|m| self.kept(m.id).is_none());
        if !(hours > 0.0) {
            return v;
        }
        let now = self.st.now.minute().0;
        let first = now.div_euclid(60);
        let begin = now.rem_euclid(60) as f64 / 60.0;
        let end = begin + hours.min(SEARCH_MAX_H);
        for h in 0..end.ceil() as i64 {
            let (from, to) = ((begin - h as f64).max(0.0), (end - h as f64).min(1.0));
            v.extend(self.beasts_of_hour((site, place), first + h, (from, to), false));
        }
        v.sort_by(|a, b| b.kg.total_cmp(&a.kg).then(a.id.cmp(&b.id)));
        v.dedup_by_key(|m| m.id);
        v
    }

    /// \[NEW\] The animal with this number at a place: one with a row, or one in sight there.
    pub(crate) fn beast_here(&self, site: SiteId, place: PlaceId, id: CreatureId) -> Option<Met> {
        self.beast_among(None, (site, place), id)
    }

    /// `beast_here` for who looked already which animals are in sight there (`beasts_at`).
    pub(crate) fn beast_among(
        &self,
        seen: Option<&[Met]>,
        (site, place): (SiteId, PlaceId),
        id: CreatureId,
    ) -> Option<Met> {
        if let Some(c) = self.st.creatures.get(id) {
            let here = self
                .st
                .whereabouts
                .place_at(ActorId::Creature(id), self.st.now)
                == Some(place);
            return (c.alive && c.site == site && here)
                .then(|| self.beast_of(site, &c.name, id))
                .flatten();
        }
        match seen {
            Some(seen) => seen.iter().find(|m| m.id == id).cloned(),
            None => self.beasts_at(site, place).into_iter().find(|m| m.id == id),
        }
    }

    /// Brings an animal into the world: its row and its place. A second time changes nothing.
    pub(super) fn bring_beast(&mut self, site: SiteId, place: PlaceId, m: &Met) {
        self.new_beast(site, place, m.id, &m.name);
    }

    /// The row and the place of an animal of a kind.
    pub(crate) fn new_beast(&mut self, site: SiteId, place: PlaceId, id: CreatureId, name: &str) {
        if !self.st.creatures.contains(id) {
            self.st.creatures.insert(
                id,
                we_sim::state::Creature {
                    id,
                    species: Some(we_links::creatures::fauna_species_id(self.seed, name)),
                    site,
                    alive: true,
                    body: None,
                    cursor: None,
                    name: name.to_string(),
                },
            );
        }
        crate::engine::place_now(&mut self.st, ActorId::Creature(id), place);
    }

    /// \[NEW\] The body of an animal that people keep, as the land store has it.
    pub(crate) fn kept(&self, id: CreatureId) -> Option<land::HerdBody> {
        let me = TargetRef::Actor(ActorId::Creature(id));
        self.land_store(|x| x.herd.get(&me).filter(|r| !r.dead)?.body.clone())?
    }

    /// Whether it is in harness.
    pub(crate) fn harnessed(&self, id: CreatureId) -> bool {
        let me = TargetRef::Actor(ActorId::Creature(id));
        self.land_store(|x| x.rec(&me).harnessed).unwrap_or(false)
    }

    /// \[NEW\] An animal that grew tamer by an act stays with people from now on: it has a row, a place and a body that must
    /// eat, and there is one less in the wild.
    pub(crate) fn takes_to(&mut self, id: CreatureId, site: SiteId, place: PlaceId) {
        let me = TargetRef::Actor(ActorId::Creature(id));
        let tamer = self.land_store(|x| {
            let r = x.rec(&me);
            r.tame > 0.0 && r.body.is_none() && !r.dead && !r.fled
        });
        if tamer != Some(true) {
            return;
        }
        // He came upon it in this hour or in one of the last.
        let hour = self.st.now.minute().0.div_euclid(60);
        let row = self.st.creatures.get(id).map(|c| c.name.clone());
        let met = match row {
            Some(name) => self.beast_of(site, &name, id),
            None => (0..3).find_map(|back| {
                let v = self.beasts_of_hour((site, place), hour - back, (0.0, 1.0), false);
                v.into_iter().find(|m| m.id == id)
            }),
        };
        let Some(m) = met else {
            self.gap("world.herd.unknown", format!("{id:?} is not met any more"));
            return;
        };
        self.new_beast(site, place, id, &m.name);
        let ground = TargetRef::Place(place);
        let mut body = land::HerdBody::of(&m.name, m.card, m.kg, m.age_y, ground.clone());
        let key = Stream::root(self.seed).domain(HUNT).sub(id.0);
        body.female = key.unit("female") < 0.5;
        self.with_land(|x| {
            x.herd_in(&me, body);
            x.take_game(&ground, &m.name, 1.0);
        });
    }

    /// \[NEW\] A beast of the herds died of hunger or of age: its carcass lies where it stood.
    pub(crate) fn herd_died(
        &mut self,
        id: CreatureId,
        kg: f64,
        fat_kg: f64,
        owner: Option<ActorId>,
        cause: String,
        at: Instant,
    ) {
        let end = BeastEnd::Dead {
            kg,
            fat_kg: Some(fat_kg),
            owner,
            pos: None,
            cause,
        };
        self.end_beast(id, end, at);
    }

    /// \[NEW\] Beasts that their keepers slaughtered and cut up: the flesh and the entrails come on the stall, the hide into the
    /// store, blood and bones lie in the yard.
    pub(crate) fn cut_up(
        &mut self,
        site: SiteId,
        slain: Vec<(TargetRef, land::HerdBody)>,
        at: Instant,
    ) {
        let make = we_contracts::makeup::data();
        let share = |part: &str| make.parts.get(part).map_or(0.0, |p| p.share);
        let flesh = 1.0 - make.parts.values().map(|p| p.share).sum::<f64>();
        let yard = self.st.yard(site);
        for (id, body) in slain {
            let kg = body.kg();
            for (spec, part) in [(make.flesh.as_str(), flesh), ("offal", share("offal"))] {
                if let Ok(spec) = SpecKey::new(spec) {
                    we_sim::larder::bring_in(&mut self.st, &self.or, site, &spec, part * kg, at);
                }
            }
            if let Ok(hide) = SpecKey::new("hide") {
                we_sim::wares::put_kg(&mut self.st, site, &hide, share("hide") * kg);
            }
            let rest = (share("blood") + share("bone")) * kg;
            let was = we_contracts::lump::Was {
                species: None,
                person: None,
            };
            if let Some(l) = we_contracts::lump::Lump::of_body(rest, 0.0, 0.0, None, at, was) {
                self.st
                    .matter_out
                    .came(we_contracts::lump::Sink::Body, &l.stuff);
                self.st.to_ground(Some(yard), &l.stuff);
            }
            if let TargetRef::Actor(ActorId::Creature(id)) = id {
                self.beast_told(id, "dead", at);
            }
        }
    }

    /// \[NEW\] What an act of the land family says of an animal that has a row: it ran away, or it was killed and its
    /// carcass is laid down by the act. The rest its record in the land store holds.
    pub(crate) fn beast_told(&mut self, id: CreatureId, key: &str, at: Instant) {
        match key {
            "fled" => self.end_beast(id, BeastEnd::Fled, at),
            "dead" => {
                let me = ActorId::Creature(id);
                if self.st.creatures.remove(id).is_some() {
                    self.st.whereabouts.remove(me);
                    self.st.end_contacts(me, at);
                }
            }
            _ => {}
        }
    }

    /// The body of an animal for a scene.
    pub(super) fn load_beast(
        &self,
        s: &Scene,
        site: SiteId,
        m: &Met,
        pos: Xy,
    ) -> Result<SceneActor, SceneError> {
        let wild = self.st.sites.get(site).and_then(|x| x.wild.as_ref());
        wild.and_then(|w| {
            we_links::creatures::individual(
                s,
                &w.fauna,
                &m.name,
                m.actor(),
                m.id.0,
                m.age_y,
                m.card.flee_m(),
                m.hungry,
                pos,
            )
        })
        .ok_or_else(|| SceneError::Spec(format!("{}: no such animal lives here", m.name)))
    }

    /// \[NEW\] Reads the life of the country round a place where animals can be, once. Without a planet there is none.
    pub(super) fn read_wild_at(&mut self, site: SiteId, place: PlaceId) {
        let g = self.graphs.get(&site);
        let open = g
            .and_then(|g| g.place(place))
            .is_some_and(|p| wild_kind(p.kind));
        if open && self.or.model.is_some() {
            self.read_wild(site);
        }
    }

    /// \[NEW\] A new hour of the wild: the animals of the last one are forgotten, and the country round the settlements
    /// in focus is known, so that whoever looks round there sees what lives in it.
    pub(crate) fn wild_hour(&mut self) {
        self.forget_beasts();
        let near: Vec<(SiteId, PlaceId)> = self
            .graphs
            .iter()
            .filter(|(id, _)| {
                let s = self.st.sites.get(**id);
                s.is_some_and(|s| s.lod == Lod::Active && s.wild.is_none())
            })
            .filter_map(|(id, g)| {
                let p = g.graph.places.iter().find(|p| wild_kind(p.kind))?;
                Some((*id, p.id))
            })
            .collect();
        for (site, place) in near {
            self.read_wild_at(site, place);
        }
    }

    /// Whom of the people at a place a hungry beast goes for: any of them alike \[unverified\].
    pub(super) fn prey_of(&self, m: &Met, who: &[PersonId]) -> Option<PersonId> {
        Stream::root(self.seed)
            .domain(HUNT)
            .sub(m.id.0)
            .pick("prey", who)
            .copied()
    }

    /// Where an animal stands in the arena when it is first seen: a point of its own that nobody holds, at the edge when
    /// it comes in.
    pub(super) fn beast_spot(&self, s: &Scene, m: &Met, comes: bool) -> Xy {
        let key = Stream::root(self.seed).domain(HUNT).sub(m.id.0);
        let side = s.side_m;
        let taken: Vec<Xy> = s.actors.values().filter_map(|x| x.pos).collect();
        (0..8u64)
            .map(|k| {
                let (x, y) = (key.unit(("x", k)) * side, key.unit(("y", k)) * side);
                match key.below(("edge", k), 4) {
                    _ if !comes => Xy { x, y },
                    0 => Xy { x, y: 0.0 },
                    1 => Xy { x, y: side },
                    2 => Xy { x: 0.0, y },
                    _ => Xy { x: side, y },
                }
            })
            .find(|p| taken.iter().all(|q| q.dist(*p) >= stage::SEAT_MIN_M))
            .unwrap_or_else(|| {
                let wall = Xy {
                    x: side / 2.0,
                    y: 0.0,
                };
                stage::wall_spot(wall, &taken, side)
            })
    }

    /// The animals about the place of an open scene that are not in it yet come into it, as far as there is room: nobody's
    /// ally, each at its own point. Called once an hour of the world, for the animals are those of the hour.
    pub(super) fn beasts_come(&mut self, id: SceneId) {
        let Some(run) = self.scenes.get(&id) else {
            return;
        };
        let hour = |i: u32| run.time_of(i).minute().0.div_euclid(60);
        let i = run.scene.moment;
        if i == 0 || hour(i) == hour(i - 1) {
            return;
        }
        let (site, place) = (run.site, run.spec.place);
        let room = AUTO_CAST_MAX.saturating_sub(run.scene.actors.len());
        let now = self.st.now;
        for m in self.beasts_at(site, place).into_iter().take(room) {
            let Some(run) = self.scenes.get(&id) else {
                return;
            };
            let pos = self.beast_spot(&run.scene, &m, true);
            match self.load_beast(&run.scene, site, &m, pos) {
                Ok(a) => {
                    if let Some(run) = self.scenes.get_mut(&id) {
                        run.scene.actors.insert(m.actor(), a);
                    }
                    self.bring_beast(site, place, &m);
                    self.join_scene(id, m.actor(), now);
                    self.emit(WorldEvent::ActorAdmitted {
                        scene: id,
                        actor: m.actor(),
                        door: false,
                    });
                }
                Err(e) => self.gap("world.scene.beast", e.to_string()),
            }
        }
    }

    /// What became of the animals of a scene: the dead fall where they lie, who got off the arena is away; when the scene
    /// closes the others are of the wild again. `causes`: of what the dead died; `slayer`: by whose hand.
    pub(super) fn settle_beasts(
        &mut self,
        run: &SceneRun,
        causes: &BTreeMap<ActorId, String>,
        slayer: impl Fn(ActorId) -> Option<ActorId>,
        at: Instant,
        closes: bool,
    ) {
        let fled = |a: ActorId| {
            let f = run.scene.fight.as_ref();
            f.is_some_and(|f| f.has_status(a, we_contracts::scales::FightStatus::Fled))
        };
        for (a, x) in &run.scene.actors {
            let Some(id) = a.creature().filter(|b| self.st.creatures.contains(*b)) else {
                continue;
            };
            let end = if !x.alive {
                let cause = causes.get(a).cloned();
                BeastEnd::Dead {
                    kg: x.sheet.mass_kg,
                    fat_kg: None,
                    owner: slayer(*a),
                    pos: x.pos,
                    cause: cause.unwrap_or_else(|| DEATH_CAUSE_UNKNOWN.to_string()),
                }
            } else if x.pos.is_none() || fled(*a) {
                BeastEnd::Fled
            } else if closes {
                BeastEnd::Stays
            } else {
                continue;
            };
            self.end_beast(id, end, at);
        }
    }

    /// The one way of an animal out of the world: its row and its place go. A dead one leaves its carcass where it fell
    /// and one animal less in the country; one that lives is one of the wild again.
    fn end_beast(&mut self, id: CreatureId, end: BeastEnd, at: Instant) {
        use we_sim::remains::{lay_animal, BeastDead, Spot};
        use we_sim::SimEvent;
        let me = ActorId::Creature(id);
        // The body of one that people keep goes with it; one that lives stays where it is.
        if matches!(end, BeastEnd::Stays) && self.kept(id).is_some() {
            return;
        }
        let kept = self
            .land_store(|x| {
                let lost = match end {
                    BeastEnd::Stays => None,
                    _ => x.herd_out(&TargetRef::Actor(me)),
                };
                let starved = matches!(
                    end,
                    BeastEnd::Dead {
                        fat_kg: Some(_),
                        ..
                    }
                );
                starved || lost.is_some() || x.rec(&TargetRef::Actor(me)).tamed
            })
            .unwrap_or(false);
        let Some(row) = self.st.creatures.remove(id) else {
            return;
        };
        let place = self.st.whereabouts.place_at(me, at);
        self.st.whereabouts.remove(me);
        let now = self.st.now;
        self.st.end_contacts(me, now);
        match end {
            BeastEnd::Stays => {}
            BeastEnd::Fled => {
                self.land_store(|x| x.herd.entry(TargetRef::Actor(me)).or_default().fled = true);
            }
            BeastEnd::Dead {
                kg,
                fat_kg,
                owner,
                pos,
                cause,
            } => {
                self.land_store(|x| {
                    x.herd.entry(TargetRef::Actor(me)).or_default().dead = true;
                    // A tame one was missing in the country already.
                    if let Some(p) = place.filter(|_| !kept) {
                        x.take_game(&TargetRef::Place(p), &row.name, 1.0);
                    }
                });
                let item = lay_animal(
                    &mut self.st,
                    BeastDead {
                        species: row.name.clone(),
                        kg,
                        fat_kg,
                        kelvin: None,
                        owner,
                        died: at,
                    },
                    place.map_or(Spot::Site(row.site), |holder| {
                        Spot::At(ItemAt::Place {
                            slot: we_contracts::scales::PlaceSlot::Place,
                            holder,
                            pos,
                        })
                    }),
                );
                self.log_sim(vec![
                    SimEvent::CreatureDied { id, cause },
                    SimEvent::Remains {
                        who: None,
                        species: Some(row.name),
                        item,
                        at,
                    },
                ]);
            }
        }
    }

    /// Forgets what the land family noted of the wild animals of past hours: nobody meets them again. Called as an
    /// hour begins, before anybody met one of its animals.
    fn forget_beasts(&mut self) {
        self.land_store(|x| {
            x.herd.retain(|k, r| {
                ((r.tamed || r.body.is_some()) && !r.dead)
                    || !matches!(k, TargetRef::Actor(ActorId::Creature(c)) if c.0 & WILD_BIT != 0)
            })
        });
    }
}
