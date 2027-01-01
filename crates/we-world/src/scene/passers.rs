//! \[NEW\] The people of a settlement who come by a fight: how many, by the crowd on the ground at this hour; who,
//! from the roster of its residents; and what they do about what they perceive. They are persons from then on: they
//! remember, testify and live on in the world.

use super::*;
use crate::genesis;
use we_contracts::scales::{FearState, LinkKind, PlaceKind, SightLevel};
use we_contracts::space::{Link, Place};
use we_environ::consts::CELL_M;
use we_mind::mind::traits::Trait;
use we_space::whereabouts::Spot;

/// Most people one fight brings out of the unnamed: each comes with his household and is followed from then on. A
/// bound of the cost, not of the crowd.
const PASSERS_MAX: usize = 4;
/// Most persons of one household of the roster, for the length of the roster to plan.
const HOUSEHOLD_MAX: u32 = 12;
/// Days back, and minutes around this hour, at which the followed people are asked where they were.
const LOOK_DAYS: i64 = 3;
const LOOK_AROUND_MIN: [i64; 7] = [-60, -40, -20, 0, 20, 40, 60];
/// Human years from which somebody goes through the streets alone \[unverified\].
const ALONE_YEARS: f64 = 6.0;
/// What a fight without a weapon threatens a stranger with, as a share of one with a weapon \[unverified\].
const BARE_HANDS: f64 = 0.5;

/// Who came by the fight of a scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Passers {
    /// People per m2 of the open ground here at this hour; None = not counted yet.
    pub per_m2: Option<f64>,
    pub came: u32,
    /// Bystander -> what he has done so far.
    #[serde(with = "we_contracts::validate::pairs")]
    pub stand: BTreeMap<ActorId, Stand>,
    /// When somebody left to call the guard; None = nobody did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub called: Option<Instant>,
    /// The guard who came for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<PersonId>,
}

/// A bystander of a fight.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stand {
    /// The moment he first perceived the fight.
    pub since: u32,
    pub cried: bool,
}

/// What a bystander makes up his mind to.
enum Does {
    /// He steps in for this one.
    StepsIn(ActorId),
    /// He gets away: to the guard house, or home.
    Leaves(PlaceId),
    Watches,
}

/// Open ground of a settlement everybody walks on.
fn public(p: &Place) -> bool {
    p.light == Light::Outdoor
        && p.medium != PlaceMedium::Water
        && p.address.is_none()
        && matches!(
            p.kind,
            PlaceKind::Street
                | PlaceKind::Yard
                | PlaceKind::Market
                | PlaceKind::Station
                | PlaceKind::Pier
        )
}

impl<S: EventStore> Engine<S> {
    /// People per m2 of the open ground of `place` now: the people of the settlement, by the share of the followed ones
    /// who were outdoors at this hour of the last days, spread over the open part of the settled area. None = no
    /// open ground of a settlement.
    fn crowd_per_m2(&self, site: SiteId, place: PlaceId, now: Instant) -> Option<f64> {
        let g = self.graphs.get(&site)?;
        if !g.place(place).is_some_and(public) {
            return None;
        }
        let area = |p: &Place| {
            p.area_m2
                .filter(|a| a.is_finite() && *a > 0.0)
                .unwrap_or(0.0)
        };
        let settled = g.graph.places.iter().filter(|p| {
            p.medium != PlaceMedium::Water
                && !matches!(p.kind, PlaceKind::Field | PlaceKind::Forest)
        });
        let (mut open, mut all) = (0.0, 0.0);
        // A street is as large as it is long: the grounds about two who stand near each other on it are partly the same.
        let street = |p: &&Place| p.key == "street" || p.key.starts_with("street.");
        let long_m = |l: &Link| match l.kind {
            LinkKind::Street => l.length_m.unwrap_or(0.0),
            _ => 0.0,
        };
        let paved = g.graph.links.iter().map(long_m).sum::<f64>() * CELL_M;
        let streets = paved.max(crate::places::STREET_M2);
        (open, all) = (open + streets, all + streets);
        for p in settled.filter(|p| !street(p)) {
            all += area(p);
            if public(p) {
                open += area(p);
            }
        }
        let s = self.st.sites.get(site)?;
        let day_min = i64::from(s.day_min());
        let (mut out, mut awake, mut n) = (0.0, 0.0, 0.0);
        for pid in self.st.residents(site) {
            let Some(b) = self
                .st
                .people
                .get(pid)
                .filter(|p| p.scene_held.is_none())
                .and_then(|p| p.body.as_ref())
            else {
                continue;
            };
            n += 1.0;
            if b.vit.conscious() && !b.asleep() {
                awake += 1.0;
            }
            let (mut there, mut asked) = (0.0, 0.0);
            for d in 0..LOOK_DAYS {
                for m in LOOK_AROUND_MIN {
                    let t = now.saturating_add(Span::minutes(m - d * day_min));
                    if t > now {
                        continue;
                    }
                    let outside = match self.st.whereabouts.spot_at(ActorId::Person(pid), t) {
                        Some(Spot::At(p)) => g.place(p).is_some_and(public),
                        Some(Spot::OnTheWay) => true,
                        Some(Spot::Away) | None => continue,
                    };
                    asked += 1.0;
                    if outside {
                        there += 1.0;
                    }
                }
            }
            if asked > 0.0 {
                out += there / asked;
            }
        }
        // The few who are followed stand for all: half a person more in one more asked (Jeffreys), as far as people
        // are awake at all.
        let share = if n > 0.0 {
            (out + 0.5 * awake / n) / (n + 1.0)
        } else {
            return None;
        };
        let people = s.population as f64;
        let ground = we_environ::consts::settlement_area_km2(people) * 1.0e6 * open / all;
        Some(people * share / ground).filter(|x| x.is_finite())
    }

    /// Brings people of the place to a fight that goes on: whoever of the followed is on his way through it, then of the
    /// unnamed at first those on the ground, then who walks into it. Their count is drawn from the crowd (Poisson), the
    /// persons are the next households of the roster of the residents. A place without a crowd, or a settlement whose
    /// people are all followed already, has only the first.
    pub(super) fn passers_by(&mut self, id: SceneId) {
        let now = self.st.now;
        let Some(run) = self.scenes.get(&id).filter(|r| r.scene.fight_live()) else {
            return;
        };
        let (site, place) = (run.site, run.spec.place);
        // Who walks through the place comes by it once: whoever stands there was known to the scene at its open.
        let free = AUTO_CAST_MAX.saturating_sub(run.scene.actors.len());
        let walking: Vec<PersonId> = self
            .who_is_at(place)
            .into_iter()
            .filter(|p| {
                let a = ActorId::Person(*p);
                self.st.whereabouts.place_at(a, now).is_none()
                    && !run.world_seen.contains(&a)
                    && self.can_be_out(*p)
                    && self
                        .st
                        .people
                        .get(*p)
                        .is_some_and(|x| x.is_at(site) && x.scene_held.is_none())
            })
            .take(free)
            .collect();
        for pid in walking {
            self.comes_by(id, pid);
        }
        let Some(run) = self.scenes.get(&id) else {
            return;
        };
        let left = PASSERS_MAX.saturating_sub(run.passers.came as usize);
        let room = left.min(AUTO_CAST_MAX.saturating_sub(run.scene.actors.len()));
        if room == 0 {
            return;
        }
        let side = run.scene.side_m;
        let (per_m2, mean) = match run.passers.per_m2 {
            None => {
                let rho = self.crowd_per_m2(site, place, now).unwrap_or(0.0);
                (rho, rho * side * side)
            }
            // Who walks in all directions at `v` crosses a line at rho v / pi per metre and second.
            Some(rho) => {
                let speeds: Vec<f64> = run
                    .scene
                    .actors
                    .values()
                    .filter_map(|x| x.walk_ms)
                    .collect();
                let v = speeds.iter().sum::<f64>() / speeds.len().max(1) as f64;
                let edge = 4.0 * side;
                (
                    rho,
                    rho * v * edge / we_core::math::PI * run.spec.step_seconds(),
                )
            }
        };
        let u = run.scene.unit(("passers", u64::from(run.scene.moment)));
        let n = we_core::rng::dist::poisson_from_unit(u, mean).min(room as u64) as usize;
        if let Some(run) = self.scenes.get_mut(&id) {
            run.passers.per_m2 = Some(per_m2);
        }
        if n == 0 {
            return;
        }
        for pid in self.bring_out(site, n) {
            if self.comes_by(id, pid) {
                if let Some(run) = self.scenes.get_mut(&id) {
                    run.passers.came += 1;
                }
            }
        }
    }

    /// One more by the fight of a scene; the scene knows of him from now on. Whether he is in it.
    fn comes_by(&mut self, id: SceneId, pid: PersonId) -> bool {
        if let Some(run) = self.scenes.get_mut(&id) {
            run.world_seen.insert(ActorId::Person(pid));
        }
        let got = self.admit_inner(id, pid);
        if let Err(e) = &got {
            self.gap("world.scene.passer", e.to_string());
        }
        got.is_ok()
    }

    /// \[NEW\] The guard somebody ran for comes to the fight that still goes on, after the way there and back.
    pub(super) fn guard_comes(&mut self, id: SceneId) {
        let Some(run) = self.scenes.get(&id).filter(|r| r.scene.fight_live()) else {
            return;
        };
        let (Some(called), None) = (run.passers.called, run.passers.guard) else {
            return;
        };
        let (site, at) = (run.site, run.next_time());
        let here = we_sim::law::guard_comes_after(&self.st, site)
            .is_some_and(|way| called.saturating_add(way) <= at);
        if !here {
            return;
        }
        let who = we_sim::law::guards_on_watch(&self.st, site, at)
            .into_iter()
            .find(|p| {
                !self
                    .sessions
                    .values()
                    .any(|s| s.person == *p && !s.by_npc())
            });
        // Nobody the world follows keeps the guard here.
        let Some(who) = who else {
            self.gap(
                "world.scene.guard",
                format!("{site:?}: no guard is followed"),
            );
            if let Some(run) = self.scenes.get_mut(&id) {
                run.passers.called = None;
            }
            return;
        };
        match self.admit_inner(id, who) {
            Ok(()) => {
                if let Some(run) = self.scenes.get_mut(&id) {
                    run.passers.guard = Some(who);
                    run.world_seen.insert(ActorId::Person(who));
                }
            }
            Err(e) => self.gap("world.scene.guard", e.to_string()),
        }
    }

    /// Up to `n` residents nobody has followed yet, each from a household of his own, the next ones of the roster of the
    /// settlement; the household is made with him. Where the roster in use holds only a part of the people, it is
    /// drawn on: a longer one has the same households at its head.
    fn bring_out(&mut self, site: SiteId, n: usize) -> Vec<PersonId> {
        let now = self.st.now;
        let Some(roster) = self.rosters.get(&site) else {
            return Vec::new();
        };
        let planned = roster.households.len();
        // Positions of the households somebody of whom is a person already (household i is at i + 1).
        let known: BTreeSet<usize> = self
            .st
            .people
            .iter()
            .map(|(_, p)| roster.position(&p.core.natural) as usize)
            .collect();
        let next = known.last().copied().unwrap_or(0).max(planned);
        let mut epoch = roster.epoch.clone();
        let town = self.st.sites.get(site).map_or(0, |s| s.population);
        let more = u32::try_from(next - planned + n + 1).unwrap_or(u32::MAX);
        epoch.want = epoch
            .base
            .saturating_add(roster.persons())
            .saturating_add(more.saturating_mul(HOUSEHOLD_MAX))
            .min(u32::try_from(town).unwrap_or(u32::MAX));
        let kinds = |s| we_sim::life::kind_or_human(&self.or, s);
        let wide = match genesis::Roster::plan(self.seed, epoch, &kinds) {
            Ok(r) => r,
            Err(e) => {
                self.gap("world.scene.passers", format!("{site:?}: {e}"));
                return Vec::new();
            }
        };
        let mut events = Vec::new();
        let mut homes: Vec<Vec<PersonId>> = Vec::new();
        let mut failed = Vec::new();
        // The last household of a roster is cut to fit it: that of the roster in use is as it stands there, that of
        // the longer one is left out.
        let end = wide.households.len().saturating_sub(1).max(planned);
        for i in (0..end).filter(|i| !known.contains(&(i + 1))) {
            if homes.len() >= n {
                break;
            }
            let from = if i < planned { roster } else { &wide };
            match genesis::materialise_household(&mut self.st, &self.or, from, i, now, &mut events)
            {
                // Nobody of it is alive any more.
                Ok(ids) if ids.is_empty() => {}
                Ok(ids) => homes.push(ids),
                Err(e) => failed.push(format!("{site:?}, household {i}: {e}")),
            }
        }
        let new: BTreeSet<PersonId> = homes.iter().flatten().copied().collect();
        if !new.is_empty() {
            genesis::settle_new(&mut self.st, &self.or, &self.derived, &new, &mut events);
        }
        self.log_sim(events);
        for about in failed {
            self.gap("world.scene.passers", about);
        }
        if new.is_empty() {
            return Vec::new();
        }
        self.refresh_places();
        // Ids are hashes: the least one of a household is a draw among those who can be out.
        homes
            .iter()
            .filter_map(|ids| ids.iter().copied().filter(|p| self.can_be_out(*p)).min())
            .collect()
    }

    /// Awake, on his feet and old enough to be in the street alone.
    fn can_be_out(&self, pid: PersonId) -> bool {
        let now = self.st.now;
        let Some(p) = self.st.people.get(pid) else {
            return false;
        };
        let grown = we_sim::life::kind_or_human(&self.or, p.core.species).years(ALONE_YEARS);
        p.core.alive
            && p.core.age_years(now) >= grown
            && p.body
                .as_ref()
                .is_some_and(|b| b.vit.conscious() && !b.asleep())
            && !self.cannot_walk(ActorId::Person(pid), now)
    }

    /// What those who stand by do in the moment about to be resolved: who perceives the fight cries out first. Then he
    /// steps in for whom he saw attacked, or who was attacked by or is somebody close to him; or he gets away, to the
    /// guard house where the settlement has one; or he stays and watches. A person with a controller decides for
    /// himself.
    pub(super) fn bystanders(&mut self, id: SceneId) {
        let Some(mut run) = self.scenes.remove(&id) else {
            return;
        };
        if run.scene.fight_live() {
            self.stand_by(&mut run, id);
        }
        self.scenes.insert(id, run);
    }

    fn stand_by(&mut self, run: &mut SceneRun, id: SceneId) {
        let at = run.next_time();
        let moment = run.scene.moment;
        let driven: BTreeSet<PersonId> = self
            .sessions
            .values()
            .filter(|s| !s.by_npc() && !s.died)
            .map(|s| s.person)
            .collect();
        let Some(fight) = run.scene.fight.as_ref() else {
            return;
        };
        let fighters: Vec<ActorId> = fight
            .bodies
            .keys()
            .copied()
            .filter(|a| {
                run.scene
                    .actors
                    .get(a)
                    .is_some_and(|x| x.alive && x.pos.is_some())
            })
            .collect();
        let by: Vec<(ActorId, PersonId)> = run
            .scene
            .present()
            .into_iter()
            .filter(|a| !fight.bodies.contains_key(a))
            .filter_map(|a| Some((a, a.person()?)))
            .filter(|(a, p)| {
                !driven.contains(p)
                    && !run.leaving.contains_key(a)
                    && run
                        .scene
                        .actors
                        .get(a)
                        .is_some_and(|x| x.able() && !x.asleep && !x.bound)
            })
            .collect();
        let mut inbox: BTreeMap<ActorId, Inbox> = BTreeMap::new();
        for (a, pid) in by {
            let perceives = run.percepts.get(&a).is_some_and(|l| {
                fighters.iter().any(|f| {
                    let (sight, heard) = we_links::attend::best_levels(l, *f);
                    sight >= SightLevel::Figure || heard.is_some_and(|h| h >= HearLevel::Voice)
                })
            });
            if !perceives {
                continue;
            }
            let stand = run.passers.stand.entry(a).or_insert(Stand {
                since: moment,
                cried: false,
            });
            if !std::mem::replace(&mut stand.cried, true) {
                let text = SpeechText("Stop! Help! They are fighting!".to_string());
                self.utter(
                    run,
                    id,
                    a,
                    &text,
                    Volume::Shout,
                    SpeechAct::Call,
                    None,
                    None,
                    false,
                    &mut inbox,
                );
                continue;
            }
            let since = stand.since;
            match self.makes_up_his_mind(run, a, pid, since, &fighters) {
                Does::Watches => {}
                Does::StepsIn(whom) => {
                    let side = run.scene.actors.get(&whom).and_then(|x| x.side);
                    if let (Some(side), Some(x)) = (side, run.scene.actors.get_mut(&a)) {
                        x.side = Some(side);
                        run.scene.society.start_sides.entry(a).or_insert(side);
                        run.scene.morale.helpers.insert(a);
                        we_links::fight::join_fight(&mut run.scene, a);
                    }
                }
                Does::Leaves(to) => {
                    if self.cannot_walk(a, at)
                        || we_sim::marks::held_fast(&self.st, pid, at).is_some()
                        || self.way_minutes(pid, to, at).is_err()
                    {
                        continue;
                    }
                    run.leaving.insert(a, (to, LeftReason::Fled));
                }
            }
        }
        for s in self.sessions.values_mut() {
            if let Some(b) = inbox.remove(&ActorId::Person(s.person)) {
                s.deliver(b);
            }
        }
    }

    /// The danger is that of the arms he sees against his own; what sets him against it are his courage and honour and
    /// how close he is to whom he would help. What of the danger his nerves do not bear drives him away.
    fn makes_up_his_mind(
        &self,
        run: &SceneRun,
        a: ActorId,
        pid: PersonId,
        since: u32,
        fighters: &[ActorId],
    ) -> Does {
        let s = &run.scene;
        let Some(me) = s.actors.get(&a) else {
            return Does::Watches;
        };
        let close = |b: ActorId| {
            me.ties
                .get(&b)
                .map_or(0.0, |t| (f64::from(t.0) / 100.0).max(0.0))
        };
        let nature = self.st.traits(pid);
        // For whom he can step in: who was attacked before his eyes, or is known to him by either of the two. The one who
        // attacked he helps by nothing, however close to him: him too he parts from the other. So those who are close
        // to both never come to stand against each other. Against whom his hands can do nothing he does not go.
        let side = |x: ActorId| s.actors.get(&x).and_then(|y| y.side);
        let near = |by: ActorId, on: ActorId| close(by).max(close(on));
        // The guard was told of it on the way, and it is his duty.
        let on_duty = run.passers.guard == Some(pid);
        let whom = we_links::society::aggressions(s)
            .into_iter()
            .filter(|(by, on, when)| {
                fighters.contains(by)
                    && fighters.contains(on)
                    && side(*by) != side(*on)
                    && (*when >= since || on_duty || near(*by, *on) > 0.0)
                    && we_links::fight::too_weak(s, a, *by) != Some(true)
            })
            .max_by(|x, y| {
                near(x.0, x.1)
                    .total_cmp(&near(y.0, y.1))
                    .then_with(|| (y.1, y.0).cmp(&(x.1, x.0)))
            });
        let bare = |armed: bool| if armed { 1.0 } else { BARE_HANDS };
        let danger = bare(fighters.iter().any(|f| we_links::society::armed(s, *f)));
        let own = if we_links::society::armed(s, a) {
            BARE_HANDS
        } else {
            1.0
        };
        let heart = nature.share(Trait::Bravery) * nature.share(Trait::Honor);
        if let Some((by, on, _)) = whom.filter(|_| me.fear != FearState::Panic) {
            if on_duty || heart + near(by, on) > danger * own {
                return Does::StepsIn(on);
            }
        }
        if me.fear != FearState::Panic && nature.share(Trait::Panic) * danger <= heart {
            return Does::Watches;
        }
        let guarded = we_sim::law::settlement_law(&self.st, run.site).guard > 0;
        let guard = Some(we_sim::law::guard_place(self.st.seed, run.site)).filter(|p| {
            guarded
                && self
                    .graphs
                    .get(&run.site)
                    .is_some_and(|g| g.place(*p).is_some())
        });
        // Who is at home already has no home to run to.
        let home = self
            .st
            .people
            .get(pid)
            .and_then(|p| p.ext.home)
            .filter(|h| *h != run.spec.place);
        // The guard is called by who minds the order of the place.
        let calls = nature.share(Trait::Obedience) >= nature.share(Trait::Panic);
        guard
            .filter(|_| calls)
            .or(home)
            .or(guard)
            .map_or(Does::Watches, Does::Leaves)
    }
}
