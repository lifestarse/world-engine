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

/// Fingerprint of a scene after a moment: clock, positions and vital flags of the cast. A scene
/// that cannot be serialized has no fingerprint: the canon error is returned.
pub(crate) fn moment_print(s: &Scene) -> Result<Hash128, EngineError> {
    let rows: Vec<(ActorId, i64, i64, bool, bool)> = s
        .actors
        .iter()
        .map(|(a, x)| {
            (
                *a,
                x.pos.map_or(i64::MIN, |p| (p.x * 1000.0).round() as i64),
                x.pos.map_or(i64::MIN, |p| (p.y * 1000.0).round() as i64),
                x.alive,
                x.able(),
            )
        })
        .collect();
    canon::to_canon_bytes(&(s.moment, s.minute, rows))
        .map(|b| canon::hash128(&b))
        .map_err(|e| EngineError::Snapshot(format!("scene moment fingerprint: {e}")))
}

/// The body's cause of death for a cause the fight tells: a shock death is one of the wounds that
/// brought the shock, or of the lost blood when no wound is left on the body. Bleeding to death is not
/// the fight's to tell: the body owns its blood (w3 3.15), knows its tourniquets and pressed wounds,
/// and dies of the loss in its own step.
pub(in super::super) fn body_death(
    cause: &str,
    wounded: bool,
) -> Option<we_body::types::DeathCause> {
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
pub(in super::super) fn fight_causes(
    events: &[we_links::scene::SceneEvent],
) -> BTreeMap<ActorId, String> {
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
pub(in super::super) fn fight_row_target(t: &Target) -> Option<ActorId> {
    match t {
        Target::Actor(a) => Some(*a),
        _ => None,
    }
}
