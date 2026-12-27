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
