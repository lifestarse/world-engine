//! Fights and chases in a scene: options, targets, bearings, sides, felt contacts, end reason, deaths, tie shifts and attack records.

use super::*;

/// Bearing of `other` relative to the facing of `me` (w3 3.6.7 `rel_angle`): Near when either is
/// off the arena or they stand at one point.
pub(crate) fn rel_bearing(
    s: &Scene,
    me: ActorId,
    other: ActorId,
) -> we_contracts::scales::BearingKey {
    use we_contracts::scales::BearingKey;
    let (Some(m), Some(q)) = (s.actors.get(&me), s.pos(other)) else {
        return BearingKey::Near;
    };
    let Some(p) = m.pos else {
        return BearingKey::Near;
    };
    we_links::geom::rel_deg(p, m.facing, q).map_or(BearingKey::Near, BearingKey::from_relative_deg)
}

/// The body's cause of death for a cause the fight tells: a shock death is one of the wounds that
/// brought the shock, or of the lost blood when no wound is left on the body. Bleeding to death is not
/// the fight's to tell: the body owns its blood (w3 3.15), knows its tourniquets and pressed wounds,
/// and dies of the loss in its own step.
pub(super) fn body_death(cause: &str, wounded: bool) -> Option<we_body::types::DeathCause> {
    use we_body::types::DeathCause as D;
    match cause {
        "asphyxia" => Some(D::Asphyxia),
        "heatstroke" => Some(D::Heatstroke),
        "hypothermia" => Some(D::Hypothermia),
        "shock" if wounded => Some(D::Wound),
        "shock" => Some(D::BloodLoss),
        _ => None,
    }
}

/// The causes of death the fight rows of a moment tell, by the one who died: the `died` rows with the
/// cause the fight gave, and the `drowned` rows. The first cause told stands; a `died` row without a
/// cause tells none. The deaths of the other links (hazards) are no fight's (`link_death_code`).
pub(super) fn fight_causes(events: &[we_links::scene::SceneEvent]) -> BTreeMap<ActorId, String> {
    use we_links::scene::SceneEventKind;
    let mut out = BTreeMap::new();
    for ev in events {
        let cause = match &ev.kind {
            SceneEventKind::Fight { code, cause, .. } if code == we_fight::Code::Died.key() => {
                cause.clone()
            }
            SceneEventKind::Fight { code, .. } if code == we_fight::Code::Drowned.key() => {
                Some(kind_code(&we_body::types::DeathCause::Drowning))
            }
            _ => None,
        };
        if let (Some(a), Some(c)) = (ev.actor, cause) {
            out.entry(a).or_insert(c);
        }
    }
    out
}

/// The actor a fight row names, from the scene target of its event (moment::FightRow keeps actor
/// targets only). One mapping for the rows and for the settle view of an NPC's fight move, so a
/// move and the rows it made always read the same aim.
pub(super) fn fight_row_target(t: &Target) -> Option<ActorId> {
    match t {
        Target::Actor(a) => Some(*a),
        _ => None,
    }
}

/// Felt kind of a fight contact code (w3 3.12.2).
pub(crate) fn felt_kind(code: &str) -> FeltKind {
    match code {
        "grabbed" | "kept" | "kept_failed" | "wrested" | "dragged" | "drag_moved" => FeltKind::Grab,
        "hit" | "free_strike" | "beast_attack" => FeltKind::Hit,
        "pushed" => FeltKind::Push,
        _ => FeltKind::Touch,
    }
}

/// The fight's own end reason (we-fight outcome over the scene's fight state), if it ended.
pub(crate) fn fight_reason(s: &Scene, hits: u32) -> Option<FightEndReason> {
    match we_links::fight::outcome_of(s, Some(hits))? {
        we_contracts::fight::FightOutcome::End(e) => Some(e.reason),
        _ => None,
    }
}

/// The fight options of an actor in a scene (`we_links::fight::options_of`): key and target actor.
/// Empty without a live fight or for someone outside it.
pub(crate) fn fight_options(s: &Scene, a: ActorId) -> Vec<(String, Option<ActorId>)> {
    we_links::fight::options_of(s, a)
        .into_iter()
        .map(|o| {
            (
                o.key.move_key().as_str().to_string(),
                o.target.as_ref().and_then(|t| t.actor()),
            )
        })
        .collect()
}

/// The quarry and the chasers of a chase scene (\[NEW\]): the quarry is the side of the first
/// cast role (the fled side of a pursuit); everyone present on another side chases. Without
/// sides the first cast member is the quarry.
pub(crate) fn chase_sides(run: &SceneRun) -> (Vec<ActorId>, Vec<ActorId>) {
    let present = run.scene.present();
    let Some(first) = run.spec.cast.first() else {
        return (Vec::new(), Vec::new());
    };
    let side = run
        .scene
        .actors
        .get(&first.actor)
        .and_then(|x| x.side)
        .or(first.side);
    let is_quarry = |a: &ActorId| match side {
        Some(s) => run.scene.actors.get(a).and_then(|x| x.side) == Some(s),
        None => *a == first.actor,
    };
    let quarry = present.iter().copied().filter(|a| is_quarry(a)).collect();
    let chasers = present.iter().copied().filter(|a| !is_quarry(a)).collect();
    (quarry, chasers)
}

/// Living enemies of `a` in the fight within `a`'s engagement reach (w3 3.6.7 `noticed`), by id,
/// with `true` when also within arm's reach (a touch line; else a hearing line). Distances are
/// between body edges (centre distance less both body radii), as the fight's own reach test.
/// A viewer without a fight sheet or with an unknown reach gets no fallback (fight data gap);
/// an enemy off the arena is skipped.
pub(crate) fn fallback_targets(s: &Scene, a: ActorId) -> Vec<(ActorId, bool)> {
    let Some(st) = s.fight.as_ref() else {
        return Vec::new();
    };
    if !st.bodies.contains_key(&a) {
        return Vec::new();
    }
    let Some((Some(reach), arm)) = we_links::fight::with_cx(s, |cx, st| {
        (
            we_fight::predicates::melee_reach(cx, st, a).value(),
            we_fight::predicates::arm_reach(cx, st, a).value(),
        )
    }) else {
        return Vec::new();
    };
    let Some(me) = s.actors.get(&a) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in we_fight::predicates::enemies(st, a) {
        let Some(x) = s.actors.get(&e).filter(|x| x.alive && x.pos.is_some()) else {
            continue;
        };
        let Some(d) = s.dist(a, e) else { continue };
        let edge = (d - me.r_body() - x.r_body()).max(0.0);
        if edge <= reach + 1e-9 {
            out.push((e, arm.is_some_and(|r| edge <= r + 1e-9)));
        }
    }
    out
}

/// \[NEW\] One blow of a fight as the save keeps it: who, on whom, with what, the dice of both, where it landed and
/// what it did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Blow {
    /// Key of the scene.
    pub scene: String,
    pub moment: u32,
    /// Start of the moment.
    pub at: Instant,
    pub by: ActorId,
    pub on: ActorId,
    pub weapon: String,
    pub distance_m: f64,
    pub speed_m_s: f64,
    pub hit: bool,
    pub part: Option<we_core::scale::BodyPart>,
    /// The roll of the striker and that of the defence.
    pub attack: Option<we_checks::CheckResult>,
    pub defense: Option<we_checks::CheckResult>,
    pub wounds: Vec<BlowWound>,
}

/// A wound a blow made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlowWound {
    pub id: we_contracts::keys::WoundId,
    pub kind: we_contracts::scales::WoundKind,
    pub severity: u8,
}

impl we_core::event::EventPayload for Blow {
    const KIND: &'static str = "world.blow";
}

impl Blow {
    /// The record of an attack with the wounds the struck body has from it.
    fn of(s: &Scene, rec: &we_checks::combat::AttackRecord) -> Blow {
        let (by, on, part) = (rec.attacker(), rec.defender(), rec.part());
        let made: BTreeSet<we_contracts::keys::WoundId> = s
            .society
            .deeds
            .iter()
            .filter(|d| d.moment == s.moment && d.actor == by && d.victim == on)
            .filter_map(|d| d.wound)
            .collect();
        let wounds = s
            .actors
            .get(&on)
            .filter(|_| rec.hit())
            .into_iter()
            .flat_map(|x| &x.sheet.wounds)
            .filter(|w| made.contains(&w.id) && w.part == part)
            .map(|w| BlowWound {
                id: w.id,
                kind: w.kind,
                severity: w.severity,
            })
            .collect();
        Blow {
            scene: s.key.clone(),
            moment: s.moment,
            at: s.start + Span::seconds(s.seconds.floor() as i64),
            by,
            on,
            weapon: rec.weapon().to_string(),
            distance_m: rec.distance_m(),
            speed_m_s: rec.impact_speed_m_s(),
            hit: rec.hit(),
            part,
            attack: rec.attack_check().cloned(),
            defense: rec.defense_check().cloned(),
            wounds,
        }
    }
}

impl<S: EventStore> Engine<S> {
    /// Tie shifts of the perceived deeds of a moment (w3 3.12.5): one appraisal per perceiving
    /// person in his role; the actor is who the perceiver saw (the true actor: perception of the
    /// fight does not misattribute deeds). Kin without a row start from their kin base.
    pub(super) fn tie_shifts(
        &mut self,
        id: SceneId,
        scene: &Scene,
        rows: &[moment::FightRow],
        after: &BTreeMap<ActorId, Vec<Percept>>,
        present: &[ActorId],
        at: Instant,
    ) {
        use we_mind::person::ties::{DeedKind, TieRole};
        for d in moment::tie_deeds(rows, Some(after), present) {
            self.emit(WorldEvent::TieDeed {
                scene: id,
                deed: kind_code(&d.deed),
                actor: d.actor,
                perceivers: d.perceivers.iter().map(|p| p.0).collect(),
            });
            let Some(ap) = d.actor.person() else { continue };
            // Who strikes back wrongs nobody (the law's own rule).
            if matches!(d.deed, DeedKind::Struck | DeedKind::Threatened)
                && we_links::society::self_defence(scene, d.actor, d.target)
            {
                continue;
            }
            let cause = kind_code(&d.deed);
            for (v, role) in &d.perceivers {
                let Some(vp) = v.person() else { continue };
                // A victim who perceived nothing of the doer has nobody to blame.
                let knows = *role == TieRole::Witness
                    || after
                        .get(v)
                        .is_some_and(|ps| moment::any_percept(ps, d.actor));
                let bases = we_sim::kin::pair_bases(&self.st, vp, ap);
                let day_min = self.st.clock_of(vp).local(at).day_minutes;
                let deed = we_mind::person::ties::PerceivedDeed {
                    kind: d.deed,
                    actor: knows.then_some(ap),
                    perceived_by: vec![vp],
                    with: None,
                    scale: 1.0,
                };
                let changes = we_mind::person::ties::apply_perceived(
                    &mut self.st.ties,
                    vp,
                    &deed,
                    *role,
                    at.minute().0,
                    &bases,
                    day_min,
                    &self.or.mind.ties,
                );
                let rows = changes
                    .into_iter()
                    .map(|change| {
                        we_sim::SimEvent::Mind(we_mind::events::MindEvent::TieChanged(
                            we_mind::events::TieChanged {
                                change,
                                cause: cause.clone(),
                            },
                        ))
                    })
                    .collect();
                self.log_sim(rows);
            }
        }
    }

    /// Notes what the rows of a moment did to those present, for `settle_minds`. Call it before the body
    /// tick: a blow that knocks a man out was still felt; one he took when out cold was not. Who is struck
    /// back in self-defence is frightened too.
    pub(super) fn note_felt(
        &self,
        run: &mut SceneRun,
        rows: &[moment::FightRow],
        after: &BTreeMap<ActorId, Vec<Percept>>,
    ) {
        for a in run.scene.present() {
            if run.scene.actors.get(&a).is_none_or(|x| x.unconscious) {
                continue;
            }
            for (by, (code, emotion, strength)) in moment::salience_by(a, rows) {
                let known = after.get(&a).is_some_and(|ps| moment::any_percept(ps, by));
                let e = run.felt.entry((a, by)).or_insert_with(|| FeltDeed {
                    code: code.clone(),
                    emotion: emotion.to_string(),
                    strength,
                    known,
                });
                e.known |= known;
                if strength > e.strength {
                    (e.code, e.emotion, e.strength) = (code, emotion.to_string(), strength);
                }
            }
        }
    }

    /// A violent act makes its doer and his victim opponents in the fight of the scene, which begins with
    /// it unless one is going on. The sides others have stay.
    pub(super) fn take_sides(&self, run: &mut SceneRun, a: ActorId, victim: ActorId) {
        use we_contracts::keys::SideId;
        let free = |s: &Scene| {
            let used: BTreeSet<SideId> = s.actors.values().filter_map(|x| x.side).collect();
            (1..).map(SideId).find(|x| !used.contains(x))
        };
        let side = |s: &Scene, who: ActorId| s.actors.get(&who).and_then(|x| x.side);
        // Whose enemies one becomes by it: the side that already fights with `foe` stands against the same man.
        let with_foes_of = |s: &Scene, foe: ActorId| {
            let his = side(s, foe)?;
            s.society
                .begun
                .keys()
                .filter_map(|(x, y)| match foe {
                    f if f == *x => side(s, *y),
                    f if f == *y => side(s, *x),
                    _ => None,
                })
                .find(|other| *other != his)
        };
        if side(&run.scene, a).is_none() {
            let given = with_foes_of(&run.scene, victim).or_else(|| {
                if side(&run.scene, victim) == Some(SideId(1)) {
                    free(&run.scene)
                } else {
                    Some(SideId(1))
                }
            });
            if let Some(x) = run.scene.actors.get_mut(&a) {
                x.side = given;
            }
        }
        let theirs = side(&run.scene, victim);
        if theirs.is_none() || theirs == side(&run.scene, a) {
            let given = with_foes_of(&run.scene, a)
                .filter(|_| theirs.is_none())
                .or_else(|| free(&run.scene));
            if let Some(x) = run.scene.actors.get_mut(&victim) {
                x.side = given;
            }
        }
        if !run.scene.fight_live() {
            run.fight_opened = we_links::fight::open_fight(&mut run.scene) || run.fight_opened;
        }
        for who in [a, victim] {
            let out = run
                .scene
                .fight
                .as_ref()
                .is_some_and(|f| !f.bodies.contains_key(&who));
            if out {
                we_links::fight::join_fight(&mut run.scene, who);
            }
        }
        we_links::society::note_begun(&mut run.scene, a, victim);
    }

    /// A person the fight killed (`FightStatus::Dead`: a choke, a shock death) dies in his world body
    /// too, by the cause the fight told; a body that is dead already keeps its own cause. A cause the
    /// fight cannot give a body (`body_death`) is a gap.
    pub(super) fn fight_deaths(&mut self, run: &SceneRun, told: &BTreeMap<ActorId, String>) {
        let Some(f) = run.scene.fight.as_ref() else {
            return;
        };
        for (a, cause) in told {
            if !f.has_status(*a, we_contracts::scales::FightStatus::Dead) {
                continue;
            }
            let Some(b) = a
                .person()
                .and_then(|p| self.st.people.get_mut(p))
                .and_then(|p| p.body.as_mut())
                .filter(|b| b.vit.alive)
            else {
                continue;
            };
            match body_death(cause, !b.wounds.is_empty()) {
                Some(c) => {
                    b.die_from_fight(c, &mut Vec::new());
                }
                None => self.gap("world.scene.body_death", format!("{a} {cause}")),
            }
        }
    }

    /// Moves the attack records of the scene's fight moments into the world's ledger (p6 8.1), so a
    /// saved and reopened world holds them. Run after every resolved moment, and at the close before
    /// the queued effects are applied: a moment that failed after its fight was resolved still gives
    /// its wounds to the world. A record that clashes with a kept one under the same id is refused by
    /// the ledger and recorded as a gap. The gap log keeps one row per subject, so the subject names the
    /// scene key, the blow and the digest of the refused record: each refused record has its own row.
    ///
    /// The id comes from the dice key of the blow: world seed, scene key (w3 3.2), own or free strike,
    /// moment, attacker and defender. The keys of automatic fights differ by minute and first person,
    /// but `open_scene` does not refuse a key that an earlier scene had: a second fight of the same
    /// people under it repeats the dice and the ids, and its differing records end as that gap.
    ///
    /// Each record is told as an event of its own too ([`Blow`]), with the wounds it made.
    pub(crate) fn keep_attacks(&mut self, scene: &mut we_links::scene::Scene) {
        let moment = std::mem::take(&mut scene.attacks);
        for rec in moment.iter() {
            let blow = Blow::of(scene, rec);
            match we_core::event::Event::new(self.st.now, we_core::event::Scope::World, &blow) {
                Ok(ev) => self.push_event(ev.by(blow.by).at_place(scene.place)),
                Err(e) => self.gap("world.event.encode", e.to_string()),
            }
            if let Err(e) = self.st.attacks.insert(rec.clone()) {
                let (id, by, on) = (rec.id(), rec.attacker(), rec.defender());
                let about = format!("{}: {id} {by} -> {on} {}: {e}", scene.key, rec.digest());
                self.gap("world.scene.attack_ledger", about);
            }
        }
    }
}
