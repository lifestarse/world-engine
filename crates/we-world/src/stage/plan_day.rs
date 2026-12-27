use super::*;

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

impl BlockKind {
    pub fn key(self) -> &'static str {
        match self {
            BlockKind::Sleep => "sleep",
            BlockKind::Road => "road",
            BlockKind::Work => "work",
            BlockKind::Home => "home",
            BlockKind::Meal => "meal",
            BlockKind::Rest => "rest",
            BlockKind::Other => "other",
        }
    }
}

/// Cuts a day into scenes (w3 3.17 `plan_day`). The span from the first block's start to the
/// last block's end is covered without holes or overlaps: blocks are sorted by (start, index) and
/// an overlapping later block waits for the earlier one; a hole is time at home.
///
/// A road block is a change of place: a meal (`meal_min`, when hunger >= `hunger_at`) and a rest
/// (`rest_min`, when tiredness >= `tired_at`) are inserted at its start as long as at least
/// `road_min` minutes of road remain, then the road. A road shorter than `road_min` is no scene of
/// its own: it joins the next block (the last block of the day: the previous one). At the same
/// place (a home or other block, or a hole) the meal and the rest are taken first, then the rest
/// of the block. Work, sleep, meal and rest blocks are never cut. A meal row clears hunger; a
/// rest or a sleep row clears tiredness.
///
/// Steps: road 10 min, sleep 30 min, else 1 min; moment caps: sleep 2, road 6, else 10.
pub fn plan_day(
    day: i64,
    blocks: &[(BlockKind, u32, u32)],
    hunger: f64,
    tired: f64,
    cfg: &SceneConfig,
) -> Vec<PlannedScene> {
    // Sorted, clipped against each other, holes as home.
    let mut sorted: Vec<(usize, (BlockKind, u32, u32))> = blocks
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, b)| b.2 > 0)
        .collect();
    sorted.sort_by_key(|(i, b)| (b.1, *i));
    let mut rows: Vec<(BlockKind, u32, u32)> = Vec::new();
    let mut cursor: Option<u32> = None;
    for (_, (kind, start, minutes)) in sorted {
        let end = start.saturating_add(minutes);
        let from = cursor.map_or(start, |c| c.max(start));
        if let Some(c) = cursor {
            if start > c {
                rows.push((BlockKind::Home, c, start - c));
            }
        }
        if end > from {
            rows.push((kind, from, end - from));
            cursor = Some(end);
        }
    }
    // Short roads join the next block (or the previous one at the end of the day).
    let mut i = 0;
    while i < rows.len() {
        let (kind, start, minutes) = rows[i];
        if kind == BlockKind::Road && minutes < cfg.road_min && rows.len() > 1 {
            rows.remove(i);
            if i < rows.len() {
                rows[i].1 = start;
                rows[i].2 += minutes;
            } else {
                rows[i - 1].2 += minutes;
            }
            continue;
        }
        i += 1;
    }
    let mut list: Vec<(BlockKind, u32, u32)> = Vec::new();
    let mut need_meal = hunger >= cfg.hunger_at;
    let mut need_rest = tired >= cfg.tired_at;
    for (kind, start, minutes) in rows {
        let (mut start, mut minutes) = (start, minutes);
        match kind {
            BlockKind::Meal => need_meal = false,
            BlockKind::Rest | BlockKind::Sleep => need_rest = false,
            BlockKind::Road => {
                // A change of place: meal and rest while enough road remains.
                if need_meal && minutes >= cfg.meal_min + cfg.road_min {
                    list.push((BlockKind::Meal, start, cfg.meal_min));
                    start += cfg.meal_min;
                    minutes -= cfg.meal_min;
                    need_meal = false;
                }
                if need_rest && minutes >= cfg.rest_min + cfg.road_min {
                    list.push((BlockKind::Rest, start, cfg.rest_min));
                    start += cfg.rest_min;
                    minutes -= cfg.rest_min;
                    need_rest = false;
                }
            }
            BlockKind::Home | BlockKind::Other => {
                // The same place: meal, rest, then the remainder.
                if need_meal && minutes > cfg.meal_min {
                    list.push((BlockKind::Meal, start, cfg.meal_min));
                    start += cfg.meal_min;
                    minutes -= cfg.meal_min;
                    need_meal = false;
                }
                if need_rest && minutes > cfg.rest_min {
                    list.push((BlockKind::Rest, start, cfg.rest_min));
                    start += cfg.rest_min;
                    minutes -= cfg.rest_min;
                    need_rest = false;
                }
            }
            BlockKind::Work => {}
        }
        list.push((kind, start, minutes));
    }
    list.iter()
        .enumerate()
        .map(|(i, (kind, start, minutes))| {
            let (step, cap) = match kind {
                BlockKind::Road => (cfg.step_road_min, cfg.max_road),
                BlockKind::Sleep => (cfg.step_sleep_min, cfg.max_sleep),
                _ => (cfg.default_step_min, cfg.default_max),
            };
            let step = step.max(1);
            PlannedScene {
                key: format!("d{day}:{i:02}:{}", kind.key()),
                kind: *kind,
                start_min: *start,
                minutes: *minutes,
                step_min: step,
                max_moments: cap.min(minutes.div_ceil(step)).max(1),
            }
        })
        .collect()
}

/// Leave by schedule (w3 3.14): with a shift `[s0, s1)` and `road` minutes to work, a person is
/// due to leave while `start = s0 - road <= local < s1`; a departure before midnight wraps.
pub fn schedule_due(local: u32, s0: u32, s1: u32, road: u32, day_minutes: u32) -> bool {
    let start = i64::from(s0) - i64::from(road);
    let (l, end, dm) = (i64::from(local), i64::from(s1), i64::from(day_minutes));
    if start >= 0 {
        start <= l && l < end
    } else {
        l >= start + dm || l < end
    }
}

/// The block of a life-agent schedule row (w3 3.17 "blocks of the life agent's schedule"): the
/// role with the highest score (ties: the first in role order) - sleep, work, eat or drink as a
/// meal, rest; washing, housing, talk and an empty row are time at home.
pub fn role_block(scores: &we_mind::agency::schedule::RoleScores) -> BlockKind {
    use we_mind::Role;
    let mut best: Option<(Role, i32)> = None;
    for (r, s) in scores {
        if best.is_none_or(|b| *s > b.1) {
            best = Some((*r, *s));
        }
    }
    match best.map(|b| b.0) {
        Some(Role::Sleep) => BlockKind::Sleep,
        Some(Role::Work) => BlockKind::Work,
        Some(Role::Eat | Role::Drink) => BlockKind::Meal,
        Some(Role::Rest) => BlockKind::Rest,
        Some(Role::Flee) => BlockKind::Other,
        Some(Role::Wash | Role::Housing | Role::Talk) | None => BlockKind::Home,
    }
}

/// Blocks of a local day from schedule rows sampled every `step` minutes from minute 0
/// (`rows[i]` covers `[i*step, (i+1)*step)`, the last clipped to the day): consecutive equal
/// kinds merge; the road to work (`road` minutes) is cut from the block before each work block
/// and the road home from the block after it. Sorted, no overlap, covering the day.
pub fn schedule_blocks(
    rows: &[BlockKind],
    step: u32,
    road: u32,
    day_minutes: u32,
) -> Vec<(BlockKind, u32, u32)> {
    let dm = day_minutes.max(1);
    let step = step.max(1);
    let mut out: Vec<(BlockKind, u32, u32)> = Vec::new();
    for (i, k) in rows.iter().enumerate() {
        let start = (i as u32).saturating_mul(step);
        if start >= dm {
            break;
        }
        let len = step.min(dm - start);
        match out.last_mut() {
            Some(last) if last.0 == *k => last.2 += len,
            _ => out.push((*k, start, len)),
        }
    }
    if road == 0 {
        return out;
    }
    let mut with_road: Vec<(BlockKind, u32, u32)> = Vec::new();
    let n = out.len();
    for i in 0..n {
        let (k, s, m) = out[i];
        let mut s = s;
        let mut m = m;
        let next_work = i + 1 < n && out[i + 1].0 == BlockKind::Work && k != BlockKind::Work;
        let prev_work = i > 0 && out[i - 1].0 == BlockKind::Work && k != BlockKind::Work;
        if prev_work && m > 0 {
            let r = road.min(m);
            with_road.push((BlockKind::Road, s, r));
            s += r;
            m -= r;
        }
        if next_work && m > 0 {
            let r = road.min(m);
            if m > r {
                with_road.push((k, s, m - r));
            }
            with_road.push((BlockKind::Road, s + m - r, r));
            continue;
        }
        if m > 0 {
            with_road.push((k, s, m));
        }
    }
    with_road
}

/// The blocks of a person's local day (\[NEW\]: the source reads them from the life agent's
/// schedule rows; here they follow the job): sleep before waking, home, the road to work, the
/// shift, the road back, home, sleep. Blocks are clipped to `[0, day_minutes)`, sorted by start
/// and never overlap. `shift` is in local minutes, `road` local minutes one way.
pub fn day_blocks(
    shift: Option<(u32, u32)>,
    workday: bool,
    road: u32,
    day_minutes: u32,
) -> Vec<(BlockKind, u32, u32)> {
    let dm = day_minutes.max(1);
    let scale = |std: u32| (u64::from(std) * u64::from(dm) / 1440) as u32;
    let sleep = scale(SLEEP_STD_MIN);
    // Day-relative rows from waking: (kind, length).
    let mut rows: Vec<(BlockKind, u32)> = Vec::new();
    let wake = match shift.filter(|_| workday) {
        Some((s0, s1)) => {
            let len = (i64::from(s1) - i64::from(s0)).rem_euclid(i64::from(dm)) as u32;
            let morning = scale(MORNING_STD_MIN);
            let road = road.min(dm / 4);
            let used = morning + 2 * road + len + sleep;
            if used > dm {
                // A shift that leaves no evening: sleep shrinks to what is left.
                rows.push((BlockKind::Home, morning.min(dm)));
            } else {
                rows.push((BlockKind::Home, morning));
            }
            rows.push((BlockKind::Road, road));
            rows.push((BlockKind::Work, len));
            rows.push((BlockKind::Road, road));
            let left = dm.saturating_sub(morning + 2 * road + len);
            let sl = sleep.min(left);
            rows.push((BlockKind::Home, left - sl));
            rows.push((BlockKind::Sleep, sl));
            (i64::from(s0) - i64::from(road) - i64::from(morning)).rem_euclid(i64::from(dm)) as u32
        }
        None => {
            rows.push((BlockKind::Home, dm - sleep));
            rows.push((BlockKind::Sleep, sleep));
            scale(FREE_WAKE_STD)
        }
    };
    // Lay the rows on the circle from waking and cut them at midnight.
    let mut out: Vec<(BlockKind, u32, u32)> = Vec::new();
    let mut t = wake;
    for (k, len) in rows {
        if len == 0 {
            continue;
        }
        let end = t + len;
        if end <= dm {
            out.push((k, t, len));
        } else if t >= dm {
            out.push((k, t - dm, len));
        } else {
            out.push((k, t, dm - t));
            out.push((k, 0, end - dm));
        }
        t = end;
    }
    let mut norm: Vec<(BlockKind, u32, u32)> =
        out.into_iter().map(|(k, s, l)| (k, s % dm, l)).collect();
    norm.sort_by_key(|r| r.1);
    // Join neighbours of one kind (the cut at midnight), keep no overlap.
    let mut merged: Vec<(BlockKind, u32, u32)> = Vec::new();
    for r in norm {
        if let Some(last) = merged.last_mut() {
            if last.0 == r.0 && last.1 + last.2 == r.1 {
                last.2 += r.2;
                continue;
            }
            if last.1 + last.2 > r.1 {
                continue;
            }
        }
        merged.push(r);
    }
    merged
}
