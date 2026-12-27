use super::*;

impl PatchGround {
    pub fn check(&self) -> SimResult<()> {
        if self.tiles.len() != GRID * GRID || self.biome.len() != GRID * GRID {
            return Err(bad("ground", "41 x 41 tiles and biomes"));
        }
        if !self.t_c.is_finite() {
            return Err(bad("ground.t_c", "finite"));
        }
        Ok(())
    }

    pub fn tile(&self, tx: usize, ty: usize) -> Tile {
        self.tiles[ty * GRID + tx]
    }

    pub fn set(&mut self, tx: usize, ty: usize, t: Tile) {
        if tx < GRID && ty < GRID {
            self.tiles[ty * GRID + tx] = t;
        }
    }

    pub(in super::super) fn tile_at(&self, x: f64, y: f64) -> Option<Tile> {
        cell_of(x, y).map(|(tx, ty)| self.tile(tx, ty))
    }

    pub fn passable(&self, m: Medium, x: f64, y: f64) -> bool {
        self.tile_at(x, y).is_some_and(|t| m.passable(t))
    }

    pub(in super::super) fn cells(&self, m: Medium) -> Vec<usize> {
        (0..GRID * GRID)
            .filter(|i| m.passable(self.tiles[*i]))
            .collect()
    }
}

pub(in super::super) fn cell_of(x: f64, y: f64) -> Option<(usize, usize)> {
    if !((0.0..SIZE_M).contains(&x) && (0.0..SIZE_M).contains(&y)) {
        return None;
    }
    Some((
        ((x / CELL_M) as usize).min(GRID - 1),
        ((y / CELL_M) as usize).min(GRID - 1),
    ))
}

pub(in super::super) fn centre(i: usize) -> (f64, f64) {
    (
        (i % GRID) as f64 * CELL_M + CELL_M / 2.0,
        (i / GRID) as f64 * CELL_M + CELL_M / 2.0,
    )
}

impl PatchSky for NoSky {
    fn sun_elev_deg(&self, _m: i64) -> Option<f64> {
        None
    }
    fn lux(&self, _m: i64) -> Option<f64> {
        None
    }
}

/// Largest-remainder split of `total` over weights (ties of the fraction by the given order of
/// `weights`; callers pass them sorted by species id). s10 4.2.
pub fn split_largest_remainder(total: u64, weights: &[(String, u64)]) -> Vec<u64> {
    let sum: u128 = weights.iter().map(|w| u128::from(w.1)).sum();
    if sum == 0 {
        return vec![0; weights.len()];
    }
    let mut out: Vec<u64> = Vec::with_capacity(weights.len());
    let mut rem: Vec<(u128, &str, usize)> = Vec::new();
    for (i, (k, w)) in weights.iter().enumerate() {
        let num = u128::from(total) * u128::from(*w);
        out.push((num / sum) as u64);
        rem.push((num % sum, k.as_str(), i));
    }
    let mut left = total - out.iter().sum::<u64>();
    rem.sort_by(|a, b| b.0.cmp(&a.0).then(a.2.cmp(&b.2)));
    for (_, _, i) in rem {
        if left == 0 {
            break;
        }
        out[i] += 1;
        left -= 1;
    }
    out
}

pub(in super::super) fn diet(eats: &[&str]) -> Vec<DietItem> {
    eats.iter()
        .map(|e| {
            if *e == "sapient" {
                DietItem::Sapient
            } else {
                DietItem::Species((*e).to_string())
            }
        })
        .collect()
}

/// Groups of a patch: minds split by largest remainder, fauna by density (s10 4.2).
pub fn population(req: &PatchRequest, ground: &PatchGround) -> Vec<Group> {
    let mut groups = Vec::new();
    let cells = |m: Medium| ground.cells(m).len();
    let rows: Vec<&RosterRow> = req.roster.iter().filter(|r| cells(r.medium) > 0).collect();
    let mut keyed: Vec<(String, u64, &RosterRow)> = rows
        .iter()
        .map(|r| (format!("sp{}", r.species.0), r.count, *r))
        .collect();
    // Ties of the fractional part by species id, numerically (s10 4.2).
    keyed.sort_by_key(|k| k.2.species.0);
    let weights: Vec<(String, u64)> = keyed.iter().map(|k| (k.0.clone(), k.1)).collect();
    let split = split_largest_remainder(req.people_here.min(MAX_PEOPLE), &weights);
    for ((name, _, r), n) in keyed.iter().zip(split) {
        if n > 0 {
            groups.push(Group {
                species: name.clone(),
                mind: true,
                medium: r.medium,
                count: n as u32,
                span_y: r.lifespan_y.unwrap_or(75.0),
                speed_m_min: r.speed_ms.map(|s| s * 60.0).unwrap_or(r.medium.speed()),
                eats: Vec::new(),
            });
        }
    }
    // "Nothing is known about life here" without any roster people: no animals.
    if !req.roster.iter().any(|r| r.count > 0) {
        return groups;
    }
    let kind = SettlementKind::of(req.people_here);
    let tame = kind.tameness();
    let mean_rich = ground.biome.iter().map(|b| b.richness()).sum::<f64>() / (GRID * GRID) as f64;
    let s = stream(req.seed, D_PATCH)
        .sub("fauna")
        .sub(req.place_key.as_str());
    let mut total = 0u32;
    for row in &FAUNA {
        let n_cells = cells(row.medium);
        if n_cells == 0
            || (!row.eats.is_empty()
                && matches!(kind, SettlementKind::Town | SettlementKind::BigCity))
        {
            continue;
        }
        let rich = match (req.eco, row.medium) {
            (Some(e), Medium::Water) => e.rich_water,
            (Some(e), _) => e.rich_land,
            (None, _) => mean_rich,
        };
        let e = row.per_km2 * AREA_KM2 * rich * tame * n_cells as f64 / (GRID * GRID) as f64;
        if !(e > 0.0) {
            continue;
        }
        let mut count = e.floor().min(f64::from(MAX_FAUNA)) as u32
            + u32::from(s.unit(row.name) < e - e.floor());
        count = count.min(MAX_FAUNA - total);
        total += count;
        if count > 0 {
            groups.push(Group {
                species: row.name.to_string(),
                mind: false,
                medium: row.medium,
                count,
                span_y: row.span_y,
                speed_m_min: row.speed,
                eats: diet(row.eats),
            });
        }
    }
    groups
}

/// Largest 4-connected passable region for a medium.
pub(in super::super) fn largest_region(g: &PatchGround, m: Medium) -> Vec<usize> {
    let mut seen = vec![false; GRID * GRID];
    let mut best: Vec<usize> = Vec::new();
    for start in 0..GRID * GRID {
        if seen[start] || !m.passable(g.tiles[start]) {
            continue;
        }
        let mut region = Vec::new();
        let mut q = VecDeque::from([start]);
        seen[start] = true;
        while let Some(i) = q.pop_front() {
            region.push(i);
            for n in neighbours(i) {
                if !seen[n] && m.passable(g.tiles[n]) {
                    seen[n] = true;
                    q.push_back(n);
                }
            }
        }
        if region.len() > best.len() {
            best = region;
        }
    }
    best.sort_unstable();
    best
}

pub(in super::super) fn neighbours(i: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (i % GRID, i / GRID);
    let mut v = [usize::MAX; 4];
    if x > 0 {
        v[0] = i - 1;
    }
    if x + 1 < GRID {
        v[1] = i + 1;
    }
    if y > 0 {
        v[2] = i - GRID;
    }
    if y + 1 < GRID {
        v[3] = i + GRID;
    }
    v.into_iter().filter(|n| *n != usize::MAX)
}

pub(in super::super) fn grid_d2(a: usize, b: usize) -> usize {
    let (dx, dy) = ((a % GRID).abs_diff(b % GRID), (a / GRID).abs_diff(b / GRID));
    dx * dx + dy * dy
}

impl PatchRun {
    /// Opens a patch (s10 6.2 `open`). With `saved`, resumes it exactly; a snapshot of another format or place is an error.
    pub fn open(
        req: &PatchRequest,
        ground: PatchGround,
        saved: Option<PatchRun>,
    ) -> SimResult<PatchRun> {
        if let Some(s) = saved {
            if s.format != PATCH_FORMAT || s.key != req.place_key {
                return Err(SimError::Snapshot(
                    "patch snapshot of another format or place".to_string(),
                ));
            }
            s.ground.check()?;
            return Ok(s);
        }
        ground.check()?;
        if !req.body.age_years.is_finite() || req.body.age_years < 0.0 {
            return Err(bad("body.age_years", "finite and non-negative"));
        }
        let s = stream(req.seed, D_PATCH)
            .sub("scene")
            .sub(req.place_key.as_str())
            .sub(req.minute);
        // One raw 64-bit draw (we-core `Stream::u64`; requests/we-sim.md 16).
        let rng0 = s.u64("rng");
        let groups = population(req, &ground);
        let mut run = PatchRun {
            format: PATCH_FORMAT,
            key: req.place_key.clone(),
            seed: req.seed,
            ground,
            origin: req.minute,
            minute: 0,
            next_id: 1,
            rng: rng0,
            creatures: Vec::new(),
            noted: BTreeMap::new(),
            fatal: None,
            target: None,
            way: Vec::new(),
            groups: groups.clone(),
            people_here: req.people_here,
            lit_streets: req.lit_streets,
            body: req.body.clone(),
            kills: Vec::new(),
        };
        for g in &groups {
            for _ in 0..g.count {
                run.spawn(g);
            }
        }
        for c in &req.contacts {
            let medium = [c.medium, Medium::Land, Medium::Water]
                .into_iter()
                .find(|m| !run.ground.cells(*m).is_empty())
                .unwrap_or(c.medium);
            let cells = run.ground.cells(medium);
            let (x, y) = if cells.is_empty() {
                (SIZE_M / 2.0, SIZE_M / 2.0)
            } else {
                run.random_spot(&cells)
            };
            let dies = (((c.span_years - c.age_years) * MIN_PER_YEAR).ceil() as i64).max(1);
            let id = run.take_id();
            let heading = run.r() * TAU;
            run.creatures.push(PatchCreature {
                id,
                species: format!("sp{}", c.species.0),
                mind: true,
                medium,
                age_y: c.age_years,
                dies_at: Some(dies),
                speed_m_min: medium.speed(),
                x,
                y,
                heading_rad: heading,
                alive: true,
                full_until: 0,
                eats: Vec::new(),
                known_as: Some(c.person),
                is_focus: false,
                size_m: None,
            });
        }
        // Focus body.
        let m = req.body.medium;
        let region = largest_region(&run.ground, m);
        let spot_cell = req
            .spot
            .and_then(|(x, y)| cell_of(x, y))
            .map(|(tx, ty)| ty * GRID + tx);
        let (x, y) = match (req.spot, spot_cell) {
            (Some(p), Some(i)) if region.binary_search(&i).is_ok() => p,
            _ => {
                let want = spot_cell.unwrap_or((GRID / 2) * GRID + GRID / 2);
                region
                    .iter()
                    .min_by_key(|i| (grid_d2(**i, want), **i))
                    .map(|i| centre(*i))
                    .unwrap_or((SIZE_M / 2.0, SIZE_M / 2.0))
            }
        };
        let speed = req
            .body
            .speed_ms
            .map(|s| s * 60.0)
            .unwrap_or(m.speed() * if req.body.phase == 0 { 0.5 } else { 1.0 });
        let id = run.take_id();
        run.creatures.push(PatchCreature {
            id,
            species: format!("sp{}", req.body.species.0),
            mind: true,
            medium: m,
            age_y: req.body.age_years,
            dies_at: None,
            speed_m_min: speed,
            x,
            y,
            heading_rad: 0.0,
            alive: true,
            full_until: 0,
            eats: Vec::new(),
            known_as: req.body.person,
            is_focus: true,
            size_m: None,
        });
        Ok(run)
    }

    /// SplitMix64 on the stored state (s10 4.3), a unit in [0, 1).
    pub(in super::super) fn r(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 11) as f64 / 9_007_199_254_740_992.0
    }

    pub(in super::super) fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(in super::super) fn random_spot(&mut self, cells: &[usize]) -> (f64, f64) {
        let i = cells[((self.r() * cells.len() as f64) as usize).min(cells.len() - 1)];
        let (ox, oy) = (self.r(), self.r());
        (
            (i % GRID) as f64 * CELL_M + ox * CELL_M,
            (i / GRID) as f64 * CELL_M + oy * CELL_M,
        )
    }

    pub(in super::super) fn spawn(&mut self, g: &Group) {
        let cells = self.ground.cells(g.medium);
        if cells.is_empty() {
            return;
        }
        let span = g.span_y * (0.7 + 0.6 * self.r());
        let age = self.r() * span * 0.8;
        let (x, y) = self.random_spot(&cells);
        let dies = self.minute + (((span - age) * MIN_PER_YEAR).floor() as i64).max(1);
        let heading = self.r() * TAU;
        let id = self.take_id();
        self.creatures.push(PatchCreature {
            id,
            species: g.species.clone(),
            mind: g.mind,
            medium: g.medium,
            age_y: age,
            dies_at: Some(dies),
            speed_m_min: g.speed_m_min,
            x,
            y,
            heading_rad: heading,
            alive: true,
            full_until: 0,
            eats: g.eats.clone(),
            known_as: None,
            is_focus: false,
            size_m: None,
        });
    }

    pub(in super::super) fn focus_index(&self) -> Option<usize> {
        self.creatures.iter().position(|c| c.is_focus)
    }

    /// Moves creature `i` by `d` metres along its heading in sub-steps of at most one cell, sliding along walls (s10 4.4).
    pub(in super::super) fn advance(&mut self, i: usize, d: f64) -> bool {
        let c = &self.creatures[i];
        let parts = ((d / CELL_M).ceil() as usize).max(1);
        let (mut dx, mut dy) = (
            math::cos(c.heading_rad) * d / parts as f64,
            math::sin(c.heading_rad) * d / parts as f64,
        );
        let (mut x, mut y, m) = (c.x, c.y, c.medium);
        let (x0, y0) = (x, y);
        for _ in 0..parts {
            if self.ground.passable(m, x + dx, y + dy) {
                x += dx;
                y += dy;
            } else if dx != 0.0 && self.ground.passable(m, x + dx, y) {
                x += dx;
                dy = 0.0;
            } else if dy != 0.0 && self.ground.passable(m, x, y + dy) {
                y += dy;
                dx = 0.0;
            } else {
                break;
            }
        }
        let c = &mut self.creatures[i];
        c.x = x;
        c.y = y;
        x != x0 || y != y0
    }

    /// One minute of focus walking toward the target (s10 4.5).
    pub(in super::super) fn walk(&mut self, i: usize) {
        if self.target.is_none() {
            return;
        }
        let mut budget = self.creatures[i].speed_m_min;
        for _ in 0..4 * GRID {
            let Some(target) = self.target else { break };
            let goal = self.way.first().copied().unwrap_or(target);
            let (x, y) = (self.creatures[i].x, self.creatures[i].y);
            let left = math::hypot(goal.0 - x, goal.1 - y);
            if left <= 0.5 {
                if self.way.is_empty() {
                    self.target = None;
                } else {
                    self.way.remove(0);
                }
                continue;
            }
            if budget <= 1e-9 {
                break;
            }
            let want = left.min(budget);
            self.creatures[i].heading_rad = math::atan2(goal.1 - y, goal.0 - x);
            // Straight sub-steps without sliding: a blocked focus plans a detour instead.
            let parts = ((want / CELL_M).ceil() as usize).max(1);
            let (dx, dy) = (
                (goal.0 - x) / left * want / parts as f64,
                (goal.1 - y) / left * want / parts as f64,
            );
            let (mut nx, mut ny, m) = (x, y, self.creatures[i].medium);
            let mut done = 0usize;
            for _ in 0..parts {
                if !self.ground.passable(m, nx + dx, ny + dy) {
                    break;
                }
                nx += dx;
                ny += dy;
                done += 1;
            }
            self.creatures[i].x = nx;
            self.creatures[i].y = ny;
            budget -= want * done as f64 / parts as f64;
            if done == parts {
                continue;
            }
            if !self.way.is_empty() {
                self.target = None;
                self.way.clear();
                break;
            }
            let path = self.detour(i, target);
            match path.last().copied() {
                None => {
                    self.target = None;
                    break;
                }
                Some(last) => {
                    self.target = Some(last);
                    self.way = path;
                }
            }
        }
    }

    /// BFS over passable cells from the focus tile to the reachable cell nearest the target tile
    /// (on the same patch edge when the target tile lies on an edge); path of cell centres without the start.
    pub(in super::super) fn detour(&self, i: usize, target: (f64, f64)) -> Vec<(f64, f64)> {
        let c = &self.creatures[i];
        let (Some((sx, sy)), Some((tx, ty))) = (cell_of(c.x, c.y), cell_of(target.0, target.1))
        else {
            return Vec::new();
        };
        let (start, goal) = (sy * GRID + sx, ty * GRID + tx);
        let mut prev = vec![usize::MAX; GRID * GRID];
        let mut seen = vec![false; GRID * GRID];
        let mut q = VecDeque::from([start]);
        seen[start] = true;
        let mut reach = Vec::new();
        while let Some(n) = q.pop_front() {
            reach.push(n);
            for k in neighbours(n) {
                if !seen[k] && c.medium.passable(self.ground.tiles[k]) {
                    seen[k] = true;
                    prev[k] = n;
                    q.push_back(k);
                }
            }
        }
        let on_edge = |n: usize| -> bool {
            let (x, y) = (n % GRID, n / GRID);
            (tx == 0 && x == 0)
                || (tx == GRID - 1 && x == GRID - 1)
                || (ty == 0 && y == 0)
                || (ty == GRID - 1 && y == GRID - 1)
        };
        let edge_target = tx == 0 || ty == 0 || tx == GRID - 1 || ty == GRID - 1;
        let pick = |only_edge: bool| {
            reach
                .iter()
                .copied()
                .filter(|n| *n != start && (!only_edge || on_edge(*n)))
                .min_by_key(|n| (grid_d2(*n, goal), *n))
        };
        let Some(end) = (if edge_target {
            pick(true).or_else(|| pick(false))
        } else {
            pick(false)
        }) else {
            return Vec::new();
        };
        // No progress possible: the nearest reachable cell is not nearer than where we stand.
        if grid_d2(end, goal) >= grid_d2(start, goal) {
            return Vec::new();
        }
        let mut path = Vec::new();
        let mut n = end;
        while n != start && n != usize::MAX {
            path.push(centre(n));
            n = prev[n];
        }
        path.reverse();
        path
    }
}
