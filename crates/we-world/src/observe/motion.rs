//! \[NEW\] The movement of the driven person and of those he sees, for a client that draws frames between two steps. It is
//! read from the same state as the observation, by the same senses, and changes nothing: no handle is given here.

use super::*;
use we_contracts::scales::ArenaPosture;
use we_contracts::space::Transit;
use we_core::geo::Xy;
use we_core::time::Instant;

/// A point of the arena, m: x to the east, y to the north, from the corner of its square; to the centimetre.
pub type Spot2 = [f64; 2];

/// Who moves where, as the driven person sees it now.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MotionView {
    pub now: Instant,
    /// The place he is in; None = he has no handle for it yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<EntityRef>,
    /// None = he is in no scene, and nobody has a point inside his place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arena: Option<ArenaView>,
    pub me: Mover,
    /// Those he sees by eye, by handle.
    pub seen: Vec<Mover>,
}

/// The arena of a scene and the moment that is lived on it: all go from `Mover.from` to `Mover.to` between the two times.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ArenaView {
    pub side_m: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub door: Option<Spot2>,
    pub since: Instant,
    pub until: Instant,
}

/// One body.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Mover {
    /// None = the session has no handle for him: an observation at a decision point gives it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub who: Option<EntityRef>,
    /// Where he was at `ArenaView.since`; None = he stands at `to`, or it is not known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Spot2>,
    /// Where he is at `ArenaView.until`; None outside a scene.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Spot2>,
    /// Where he looks, degrees of the compass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub facing: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub posture: Option<ArenaPosture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gesture: Option<GestureKind>,
    /// The long act he is at. Told of himself only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub act: Option<String>,
    /// He is on his feet between two places.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub walk: Option<WalkView>,
}

/// A walk from one place of the settlement to another, along its streets.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct WalkView {
    pub leg: LegView,
    /// None = the length of the road is not known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pace_m_s: Option<f64>,
    /// Told of himself only: nobody sees where another is going and when he will be there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub way: Option<WayView>,
}

/// Where on the map (`MapView`) somebody walks now: in a line from one of these cells to the other, in all his walk at one pace.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LegView {
    /// The settlement has no plan.
    NoPlan,
    /// He walks where the plan has no ground, as in the fields, or nobody knows his road.
    OffPlan,
    Between {
        from: [i32; 2],
        to: [i32; 2],
        /// The share of the line he has done, 0..=1.
        done: f64,
    },
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct WayView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<EntityRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<EntityRef>,
    pub left: Instant,
    pub by: Instant,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metres: Option<f64>,
}

/// Whom these percepts have by eye: how well, and the gesture he is seen to make.
fn by_eye(of: Option<&Vec<Percept>>) -> BTreeMap<ActorId, (SightLevel, Option<GestureKind>)> {
    let mut out: BTreeMap<ActorId, (SightLevel, Option<GestureKind>)> = BTreeMap::new();
    for q in of.into_iter().flatten() {
        let (PerceptSource::Actor(a), PerceptLevel::Sight(l)) = (q.src, q.level) else {
            continue;
        };
        if l > SightLevel::None {
            let made = |w: &we_contracts::perception::WhatKey| GestureKind::from_key(w.as_str());
            let e = out.entry(a).or_insert((l, None));
            *e = (e.0.max(l), q.what.iter().find_map(made).or(e.1));
        }
    }
    out
}

fn cm(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn spot(p: Xy) -> Spot2 {
    [cm(p.x), cm(p.y)]
}

impl<S: EventStore> Engine<S> {
    /// What a client needs to draw the driven person and those he sees until the next step. Refused where `observe` is.
    /// It changes nothing, also at a decision point.
    pub fn motion(&self, c: ControllerId) -> Result<MotionView, ControlError> {
        let s = self.sessions.get(&c).ok_or(ControlError::NotAttached(c))?;
        let (pid, me) = (s.person, ActorId::Person(s.person));
        let alive = self.st.people.get(pid).filter(|p| p.core.alive);
        let p = alive.filter(|_| !s.died).ok_or(ControlError::Died(c))?;
        let (_, here) = self.place_of(pid).ok_or_else(|| {
            ControlError::Observation("the person is in no place of a settlement".into())
        })?;
        let place = |x: PlaceId| {
            s.handle_of(&HKey::Place(x))
                .map(|h| EntityRef::Place(Handle(h)))
        };
        let mut mine = Mover {
            who: Some(EntityRef::Me),
            act: self.at_work(me),
            ..Mover::default()
        };
        let mut seen: Vec<Mover> = Vec::new();
        let run = p.scene_held.and_then(|id| self.scenes.get(&id));
        let arena = if let Some(run) = run {
            let (sc, until) = (&run.scene, run.next_time());
            // A moment that is resolved is lived until the next one is due.
            let lived = !run.ready && sc.moment > 0 && until > self.st.now;
            let body = |a: ActorId| {
                let x = sc.actors.get(&a)?;
                let to = x.pos?;
                let from = run.lived.stood.get(&a).filter(|_| lived);
                Some(Mover {
                    from: from.map(|p| spot(*p)).filter(|p| *p != spot(to)),
                    to: Some(spot(to)),
                    facing: Some(x.facing.deg().round()),
                    ..Mover::default()
                })
            };
            if let Some(b) = body(me) {
                (mine.from, mine.to, mine.facing) = (b.from, b.to, b.facing);
            }
            mine.posture = sc.actors.get(&me).map(|x| x.posture.arena(false));
            // Between two moments he sees whom he saw at the end of the last one, and where those came from whom he had
            // in sight as it began.
            let (now, before) = if lived {
                let l = &run.lived;
                (by_eye(l.ended.get(&me)), Some(by_eye(l.began.get(&me))))
            } else {
                (by_eye(run.percepts.get(&me)), None)
            };
            for (a, (level, gesture)) in now {
                let Some(b) = body(a).filter(|_| a != me) else {
                    continue;
                };
                seen.push(Mover {
                    from: b
                        .from
                        .filter(|_| before.as_ref().is_some_and(|x| x.contains_key(&a))),
                    who: self.ref_he_has(s, a),
                    facing: b.facing.filter(|_| level >= SightLevel::Figure),
                    posture: self.posture_seen(a, level, sc.actors.get(&a)),
                    gesture,
                    ..b
                });
            }
            Some(ArenaView {
                side_m: cm(sc.side_m),
                door: sc.door_xy.map(spot),
                since: if lived {
                    run.time_of(sc.moment - 1)
                } else {
                    self.st.now
                },
                until: if lived { until } else { self.st.now },
            })
        } else {
            mine.posture = p.body.as_ref().map(|b| b.posture.arena(false));
            mine.walk = self.walk_seen(pid).map(|(view, w, metres)| WalkView {
                way: Some(WayView {
                    from: place(w.frm),
                    to: place(w.to),
                    left: w.depart,
                    by: w.arrive,
                    metres: metres.map(cm),
                }),
                ..view
            });
            let view = we_sim::senses::view_of(&self.st, &self.or, pid, here, self.st.now);
            if let Some(view) = &view {
                let mut there = self.people_noticed(view, view.light(&self.st, &self.or));
                there.sort_by_key(|x| (x.0, x.1));
                there.truncate(SEEN_MAX);
                there.retain(|(_, _, how)| how.seen > SightLevel::None);
                for (_, o, how) in there {
                    let a = ActorId::Person(o);
                    seen.push(Mover {
                        // A shape in the dark does not tell who it is (`noticed_ref`).
                        who: self.ref_he_has(s, a).filter(|_| self.told_who(pid, o, how)),
                        posture: self.posture_seen(a, how.seen, None),
                        gesture: self.gesture_shown(o),
                        walk: self.walk_seen(o).map(|(view, ..)| view),
                        ..Mover::default()
                    });
                }
            }
            None
        };
        seen.sort_by_key(|m| m.who.map_or(u32::MAX, |w| w.handle().map_or(0, |h| h.0)));
        Ok(MotionView {
            now: self.st.now,
            place: place(here),
            arena,
            me: mine,
            seen,
        })
    }

    /// The reference he has for somebody already.
    fn ref_he_has(&self, s: &Session, a: ActorId) -> Option<EntityRef> {
        let h = Handle(s.handle_of(&HKey::Actor(a))?);
        let known = a
            .person()
            .is_some_and(|p| we_sim::acquaintance::knows(&self.st, s.person, p));
        Some(if known {
            EntityRef::Known(h)
        } else {
            EntityRef::Stranger(h)
        })
    }

    fn posture_seen(
        &self,
        a: ActorId,
        level: SightLevel,
        arena: Option<&we_links::scene::SceneActor>,
    ) -> Option<ArenaPosture> {
        let signs = self.signs_seen(a, level, arena);
        signs.into_iter().find_map(|v| match v {
            we_contracts::body::VisibleSign::Posture(p) => Some(p),
            _ => None,
        })
    }

    /// The walk somebody is on between two places of his settlement as others see it, the walk itself, and the length of the
    /// road where it is known.
    fn walk_seen(&self, pid: PersonId) -> Option<(WalkView, Transit, Option<f64>)> {
        let now = self.st.now;
        let (w, road) = we_sim::homes::walks::walk_of(&self.st, pid, now)?;
        let site = self.st.people.get(pid)?.core.site;
        let leg = match road.as_ref().and_then(|r| r.leg(w.progress(now))) {
            _ if we_sim::homes::village_of(&self.st, site).is_none() => LegView::NoPlan,
            None => LegView::OffPlan,
            Some(((ax, ay), (bx, by), done)) => LegView::Between {
                from: [ax, ay],
                to: [bx, by],
                // To the centimetre on a line of a hundred metres.
                done: (done * 1e4).round() / 1e4,
            },
        };
        let metres = road.and_then(|r| r.metres);
        let pace_m_s = pace(w.depart, w.arrive, metres);
        let view = WalkView {
            leg,
            pace_m_s,
            way: None,
        };
        Some((view, w, metres))
    }
}

/// The pace of a walk of so many metres; None = the length is unknown or nothing.
fn pace(left: Instant, by: Instant, metres: Option<f64>) -> Option<f64> {
    let s = by.since(left).as_ms() as f64 / 1000.0;
    metres
        .map(|m| cm(m / s))
        .filter(|v| *v > 0.0 && v.is_finite())
}

#[cfg(test)]
mod tests;
