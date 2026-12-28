//! End rules of scenes: the defaults of each kind, those of a planned scene, and the check which rule fires after a moment.

use super::*;

/// End rules of a planned scene (w3 3.17): time of the block, the moment cap, idle and the lead
/// leaving; all but the cap only from `min_moments` on.
pub fn planned_ends(p: &PlannedScene, cfg: &SceneConfig) -> Vec<EndRule> {
    vec![
        EndRule {
            kind: EndKind::Time,
            arg: Some(IntOrStr::Int(i64::from(p.minutes))),
            min_moments: cfg.min_moments,
        },
        EndRule {
            kind: EndKind::Moments,
            arg: Some(IntOrStr::Int(i64::from(p.max_moments.max(cfg.min_moments)))),
            min_moments: 0,
        },
        EndRule {
            kind: EndKind::Idle,
            arg: Some(IntOrStr::Int(i64::from(cfg.idle_moments))),
            min_moments: cfg.min_moments,
        },
        EndRule {
            kind: EndKind::Left,
            arg: None,
            min_moments: cfg.min_moments,
        },
    ]
}

/// The first end rule that fires (w3 3.17 `ended`), evaluated after each moment:
/// the limit `min(max_moments, args of moments rules)` always applies, whatever a rule's
/// `min_moments`; an empty scene has left; then the rules in order, each skipped while
/// `moments < rule.min_moments` (its own gate only). The default rules of a kind (no `ends` in
/// the spec) get the scene config's `min_moments` on all but the fight ends and `left`.
pub fn scene_end(spec: &SceneSpec, cfg: &SceneConfig, f: &EndFacts) -> Option<EndKind> {
    let default_rules;
    let rules: &[EndRule] = if spec.ends.is_empty() {
        default_rules = default_ends(spec.kind)
            .into_iter()
            .map(|mut r| {
                if !matches!(
                    r.kind,
                    EndKind::Left
                        | EndKind::Parted
                        | EndKind::Fled
                        | EndKind::Won
                        | EndKind::BothOut
                ) {
                    r.min_moments = cfg.min_moments;
                }
                r
            })
            .collect::<Vec<_>>();
        &default_rules
    } else {
        &spec.ends
    };
    let limit = rules
        .iter()
        .filter(|r| r.kind == EndKind::Moments)
        .filter_map(|r| match r.arg {
            Some(IntOrStr::Int(n)) => u32::try_from(n.max(0)).ok(),
            _ => None,
        })
        .fold(spec.max_moments.max(1), u32::min);
    if f.moments >= limit {
        return Some(EndKind::Moments);
    }
    if f.present == 0 {
        return Some(EndKind::Left);
    }
    for r in rules {
        if f.moments < r.min_moments {
            continue;
        }
        let hit = match r.kind {
            // The limit above covers every moments rule.
            EndKind::Moments => false,
            EndKind::Time => {
                matches!(r.arg, Some(IntOrStr::Int(min)) if f.seconds >= min as f64 * 60.0)
            }
            EndKind::Event => {
                matches!(&r.arg, Some(IntOrStr::Str(code)) if f.codes.iter().any(|c| c == code))
            }
            EndKind::Left => match r.arg.as_ref().and_then(arg_person) {
                Some(who) => !f.present_persons.contains(&who),
                None => f.leads_present == 0,
            },
            EndKind::Idle => {
                let k = match r.arg {
                    Some(IntOrStr::Int(n)) if n > 0 => u32::try_from(n).unwrap_or(u32::MAX),
                    _ => cfg.idle_moments,
                };
                f.moments >= k && f.idle >= k
            }
            EndKind::ObjectiveDone => match &r.arg {
                None => f.objective_done,
                Some(IntOrStr::Str(code)) => f.objectives.iter().any(|c| c == code),
                Some(IntOrStr::Int(_)) => false,
            },
            EndKind::SideStopped => match &r.arg {
                None => f.side_stopped,
                Some(IntOrStr::Int(n)) => {
                    u64::try_from(*n).is_ok_and(|s| f.stopped_sides.contains(&s))
                }
                Some(IntOrStr::Str(s)) => s
                    .parse::<u64>()
                    .is_ok_and(|s| f.stopped_sides.contains(&s)),
            },
            EndKind::Parted | EndKind::Fled | EndKind::Won | EndKind::BothOut => {
                f.fight_end == Some(r.kind)
            }
        };
        if hit {
            return Some(r.kind);
        }
    }
    None
}

/// Default end rules of a scene kind (w3 3.17).
pub fn default_ends(kind: SceneKind) -> Vec<EndRule> {
    let rule = |kind: EndKind| EndRule {
        kind,
        arg: None,
        min_moments: 0,
    };
    match kind {
        SceneKind::Fight => vec![
            rule(EndKind::Parted),
            rule(EndKind::Fled),
            rule(EndKind::Won),
            rule(EndKind::BothOut),
            rule(EndKind::SideStopped),
            rule(EndKind::Left),
            rule(EndKind::Idle),
        ],
        SceneKind::Water | SceneKind::Chase => vec![
            rule(EndKind::ObjectiveDone),
            rule(EndKind::Left),
            rule(EndKind::Idle),
        ],
        SceneKind::Daily => vec![rule(EndKind::Left), rule(EndKind::Idle)],
    }
}

/// The person id of a rule arg: a number or `p<number>`.
pub(super) fn arg_person(a: &IntOrStr) -> Option<u64> {
    match a {
        IntOrStr::Int(n) => u64::try_from(*n).ok(),
        IntOrStr::Str(s) => s.strip_prefix('p').unwrap_or(s).parse().ok(),
    }
}
