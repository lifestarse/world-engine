//! The minute step of a patch: walking, hunting, arrivals and light, the action gate, what the focus perceives, and its known contacts.

use super::*;
use we_contracts::lump::{Lump, Was};
use we_core::time::{Instant, STD_DAY_MINUTES};

/// Energy of a kg of a whole dead body, kcal: of the substances it is made of.
fn kcal_per_kg(prey: &PatchCreature, at: Instant) -> f64 {
    let fat_kg = we_contracts::makeup::data().bodies.beast_fat * prey.kg;
    let was = Was {
        species: Some(prey.species.clone()),
        person: prey.known_as,
    };
    Lump::of_body(prey.kg, fat_kg, 0.0, None, at, was).map_or(0.0, |l| l.kcal() / l.kg())
}

impl PatchRun {
    /// Sets a walking target (s10 4.5 `go`): bearing in degrees (0 = +x, 90 = +y), metres > 0.
    pub fn go(&mut self, bearing_deg: f64, metres: f64) -> SimResult<()> {
        if !bearing_deg.is_finite() || !metres.is_finite() || metres <= 0.0 {
            return Err(bad("go", "finite bearing and positive metres"));
        }
        let Some(i) = self.focus_index() else {
            return Err(SimError::NotAllowed("no_body"));
        };
        let (x, y, m) = (
            self.creatures[i].x,
            self.creatures[i].y,
            self.creatures[i].medium,
        );
        let action = if m == Medium::Water
            || self
                .ground
                .tile_at(x, y)
                .is_some_and(|t| matches!(t, Tile::Sea | Tile::Lake))
        {
            PatchAction::Swim
        } else {
            PatchAction::Walk
        };
        if self.can_do(action).is_err() {
            return Err(SimError::NotAllowed("patch.gate"));
        }
        let b = bearing_deg.to_radians();
        let lim = SIZE_M - 0.001;
        let (mut tx, mut ty) = (x + math::cos(b) * metres, y + math::sin(b) * metres);
        // Clip the ray to the patch.
        let mut k: f64 = 1.0;
        for (p, t) in [(x, tx), (y, ty)] {
            if t < 0.0 {
                k = k.min(p / (p - t));
            } else if t > lim {
                k = k.min((lim - p) / (t - p));
            }
        }
        tx = (x + (tx - x) * k).clamp(0.0, lim);
        ty = (y + (ty - y) * k).clamp(0.0, lim);
        self.way.clear();
        self.target = Some((tx, ty));
        Ok(())
    }

    /// The action gate (s10 4.6).
    pub fn can_do(&self, a: PatchAction) -> Result<(), GateReason> {
        let Some(c) = self
            .focus_index()
            .map(|i| &self.creatures[i])
            .filter(|c| c.alive)
        else {
            return Err(GateReason::NoBody);
        };
        let tile = self.ground.tile_at(c.x, c.y);
        let in_water =
            c.medium == Medium::Water || tile.is_some_and(|t| matches!(t, Tile::Sea | Tile::Lake));
        match a {
            PatchAction::Walk => {
                if c.age_y < 1.5 {
                    return Err(GateReason::TooYoung);
                }
                if c.medium == Medium::Water {
                    return Err(GateReason::NotLandBody);
                }
                if !self.ground.passable(c.medium, c.x, c.y) {
                    return Err(GateReason::NoFooting);
                }
            }
            PatchAction::Swim => {
                if c.age_y < 1.5 {
                    return Err(GateReason::TooYoung);
                }
                let Some((tx, ty)) = cell_of(c.x, c.y) else {
                    return Err(GateReason::NoWater);
                };
                let near = (ty.saturating_sub(1)..=(ty + 1).min(GRID - 1)).any(|yy| {
                    (tx.saturating_sub(1)..=(tx + 1).min(GRID - 1)).any(|xx| {
                        matches!(
                            self.ground.tile(xx, yy),
                            Tile::Sea | Tile::Lake | Tile::River
                        )
                    })
                });
                if !near {
                    return Err(GateReason::NoWater);
                }
            }
            PatchAction::Speak => {
                if c.age_y < 2.0 {
                    return Err(GateReason::TooYoung);
                }
                if !self.body.speech {
                    return Err(GateReason::NoSpeech);
                }
            }
            PatchAction::Carry => {
                if c.age_y < 4.0 {
                    return Err(GateReason::TooSmall);
                }
            }
            PatchAction::UseTool | PatchAction::MakeFire => {
                if self.body.phase == 0 {
                    return Err(GateReason::TooSmall);
                }
                if a == PatchAction::MakeFire {
                    if in_water {
                        return Err(GateReason::InWater);
                    }
                    if !self.body.fire {
                        return Err(GateReason::CannotHandleFire);
                    }
                }
            }
        }
        Ok(())
    }

    /// Creature `v` is dead from this minute on. `by` is the hunter and the kg he swallowed.
    fn dies(&mut self, v: usize, by: Option<(u32, f64)>) {
        let minute = self.minute;
        let c = &mut self.creatures[v];
        c.alive = false;
        let row = PatchDead {
            hunter: by.map(|(id, _)| id),
            victim: c.id,
            species: c.species.clone(),
            person: c.known_as,
            kg: c.kg,
            eaten_kg: by.map_or(0.0, |(_, kg)| kg),
            minute,
        };
        self.dead.push(row);
    }

    /// Who has an empty stomach kills what he meets and eats what the stomach holds; the rest lies there.
    pub(super) fn hunt(&mut self) {
        let now = self.minute;
        if !self
            .creatures
            .iter()
            .any(|c| c.alive && !c.is_focus && !c.eats.is_empty())
        {
            return;
        }
        let mut by_tile: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, c) in self.creatures.iter().enumerate() {
            if c.alive {
                if let Some((tx, ty)) = cell_of(c.x, c.y) {
                    by_tile.entry(ty * GRID + tx).or_default().push(i);
                }
            }
        }
        for (_, here) in by_tile {
            if here.len() < 2 {
                continue;
            }
            for &h in &here {
                let hunter = &self.creatures[h];
                if !hunter.alive || hunter.eats.is_empty() || hunter.gut_kcal > 0.0 {
                    continue;
                }
                let (eats, medium) = (hunter.eats.clone(), hunter.medium);
                for &v in &here {
                    if v == h {
                        continue;
                    }
                    let prey = &self.creatures[v];
                    if !prey.alive || prey.medium != medium {
                        continue;
                    }
                    let kind = if prey.mind {
                        DietItem::Sapient
                    } else {
                        DietItem::Species(prey.species.clone())
                    };
                    if !eats.contains(&kind) {
                        continue;
                    }
                    if self.r() < ATTACK {
                        let (hunter, prey) = (&self.creatures[h], &self.creatures[v]);
                        let holds = we_contracts::animals::animals()
                            .get(&hunter.species)
                            .map_or(0.0, |r| r.stomach * hunter.kg);
                        let eaten_kg = holds.min(prey.kg);
                        let at = Instant::at_minute(self.origin + now);
                        let gut_kcal = eaten_kg * kcal_per_kg(prey, at);
                        let (hid, focus) = (hunter.id, prey.is_focus);
                        self.creatures[h].gut_kcal = gut_kcal;
                        self.dies(v, Some((hid, eaten_kg)));
                        if focus {
                            self.fatal = Some(Fatal {
                                cause: FatalCause::Predator,
                                minute: now,
                            });
                        }
                        break;
                    }
                }
            }
        }
    }

    pub(super) fn arrivals(&mut self) {
        self.creatures
            .retain(|c| c.alive || c.is_focus || c.known_as.is_some());
        let groups = self.groups.clone();
        for g in &groups {
            let living = self
                .creatures
                .iter()
                .filter(|c| {
                    c.alive
                        && !c.is_focus
                        && c.known_as.is_none()
                        && c.species == g.species
                        && c.mind == g.mind
                })
                .count() as u32;
            let short = g.count.saturating_sub(living);
            if short == 0 {
                continue;
            }
            let rate = f64::from(short) * INFLOW;
            let extra =
                (rate.floor() as u32 + u32::from(self.r() < rate - rate.floor())).min(short);
            for _ in 0..extra {
                self.spawn(g);
            }
        }
    }

    /// Advances the patch by whole minutes (s10 4.4): at most `MAX_STEP`; a dead body only allows 0.
    pub fn step(&mut self, minutes: u32, sky: &dyn PatchSky) -> SimResult<Vec<Observation>> {
        if minutes > MAX_STEP {
            return Err(bad("minutes", "0..=1440: close and reopen for longer gaps"));
        }
        if minutes > 0 && !self.body_alive() {
            return Err(SimError::NotAllowed("no_body"));
        }
        self.dead.clear();
        let mut out = Vec::new();
        for _ in 0..minutes {
            self.minute += 1;
            let now = self.minute;
            for i in 0..self.creatures.len() {
                if !self.creatures[i].alive {
                    continue;
                }
                self.creatures[i].age_y += 1.0 / MIN_PER_YEAR;
                if self.creatures[i].is_focus {
                    self.walk(i);
                    continue;
                }
                if self.creatures[i].dies_at.is_some_and(|d| d <= now) {
                    self.dies(i, None);
                    continue;
                }
                let c = &mut self.creatures[i];
                if c.gut_kcal > 0.0 {
                    let burnt = we_body::needs::kleiber_kcal_day(c.kg) / STD_DAY_MINUTES as f64;
                    c.gut_kcal = (c.gut_kcal - burnt).max(0.0);
                }
                if self.r() < 0.5 {
                    continue;
                }
                let turn = (self.r() - 0.5) * 1.2;
                let c = &mut self.creatures[i];
                c.heading_rad = (c.heading_rad + turn).rem_euclid(TAU);
                let d = c.speed_m_min;
                if !self.advance(i, d) {
                    let c = &mut self.creatures[i];
                    c.heading_rad = (c.heading_rad + core::f64::consts::FRAC_PI_2).rem_euclid(TAU);
                }
            }
            self.hunt();
            if now % 60 == 0 && self.fatal.is_none() {
                self.arrivals();
            }
            out.extend(self.observe(sky));
            if self.fatal.is_some() {
                break;
            }
        }
        Ok(out)
    }

    /// Day phase: from the sky port's sun elevation, else from the share of the local day that has passed (configurable defaults, no source).
    pub fn day_phase(&self, sky: &dyn PatchSky) -> Option<DayPhase> {
        let wm = self.origin + self.minute;
        if let (Some(e), Some(horizon)) = (sky.sun_elev_deg(wm), sky.horizon_deg()) {
            return Some(phase_of(e, horizon));
        }
        let t = self
            .ground
            .clock?
            .local(we_core::time::Instant::at_minute(wm));
        let f = f64::from(t.minute) / f64::from(t.day_minutes);
        Some(if !(0.2..0.8).contains(&f) {
            DayPhase::Night
        } else if !(0.3..0.7).contains(&f) {
            DayPhase::Twilight
        } else {
            DayPhase::Day
        })
    }

    /// Light at the focus, lux: underground 0; the sky port's lux; else by phase 10 000 / 3.4 / 0.05;
    /// lit streets at night give at least 10 lx (EN 13201-2 class P).
    pub fn light(&self, sky: &dyn PatchSky) -> Option<f64> {
        if self.body.medium == Medium::Underground {
            return Some(0.0);
        }
        let phase = self.day_phase(sky);
        let base = sky
            .lux(self.origin + self.minute)
            .or(phase.map(|p| match p {
                DayPhase::Day => 10_000.0,
                DayPhase::Twilight => 3.4,
                DayPhase::Night => 0.05,
            }))?;
        Some(
            if phase == Some(DayPhase::Night) && self.people_here > 0 && self.lit_streets {
                base.max(10.0)
            } else {
                base
            },
        )
    }

    pub(super) fn blocked(&self, a: (f64, f64), b: (f64, f64)) -> bool {
        let d = math::hypot(b.0 - a.0, b.1 - a.1);
        let n = (d / CELL_M).floor() as usize;
        (1..n).any(|i| {
            let f = i as f64 / n as f64;
            self.ground
                .tile_at(a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
                == Some(Tile::House)
        })
    }

    /// How the focus senses a creature. \[NEW\] interim rule until the we-perception senses core is
    /// wired by the scene layer: sight range from light and size, hearing from a point source with
    /// spherical spreading and 45 dB wall loss against the background, vibration within 25 m.
    pub(super) fn sense(
        &self,
        me: &PatchCreature,
        c: &PatchCreature,
        lux: Option<f64>,
    ) -> Option<(Via, bool)> {
        let d = math::hypot(c.x - me.x, c.y - me.y);
        let wall = self.blocked((me.x, me.y), (c.x, c.y));
        let size = c.size_m.unwrap_or(if c.mind { 1.7 } else { 0.5 });
        let moving = c.speed_m_min > 0.0;
        let felt = (moving && d <= 25.0) || d < 1.0;
        if me.medium == Medium::Underground {
            return felt.then_some((Via::Felt, false));
        }
        if let (Some(lx), false) = (lux, wall) {
            // Figure at 1 arcminute x 30 in daylight; shrinking with the logarithm of light \[unverified\].
            let k = ((math::log10(lx.max(1e-3)) + 3.0) / 7.0).clamp(0.02, 1.0);
            let figure = size * 115.0 * k;
            if d <= figure {
                return Some((Via::Seen, d <= figure * 0.15));
            }
        }
        if moving {
            let src = if c.medium == Medium::Water {
                60.0
            } else {
                55.0
            };
            let level = src - 20.0 * math::log10(d.max(1.0)) - if wall { 45.0 } else { 0.0 };
            let bg = if self.people_here >= 100 {
                60.0
            } else if self.people_here >= 10 {
                45.0
            } else {
                20.0
            };
            if level >= bg {
                return Some((Via::Heard, false));
            }
        }
        felt.then_some((Via::Felt, false))
    }

    pub(super) fn opaque_ref(&self, id: u32) -> u32 {
        let who = self.body.person.map(|p| p.0).unwrap_or(0);
        (stream(self.seed, D_PATCH)
            .sub("ref")
            .sub(self.key.as_str())
            .sub(who)
            .unit(u64::from(id))
            * 4_294_967_296.0) as u32
    }

    pub(super) fn warmth(&self) -> u8 {
        [-15.0, 0.0, 10.0, 18.0, 27.0, 35.0]
            .iter()
            .filter(|t| self.ground.t_c >= **t)
            .count() as u8
    }

    /// The perception slice of the focus (pure). None when the body is dead.
    pub fn perceive(&self, sky: &dyn PatchSky) -> Option<PerceptionSlice> {
        let me = self
            .focus_index()
            .map(|i| &self.creatures[i])
            .filter(|c| c.alive)?;
        let lux = self.light(sky);
        let (tx, ty) = cell_of(me.x, me.y)?;
        let mut sees: Vec<Sighting> = Vec::new();
        for c in self.creatures.iter().filter(|c| c.alive && !c.is_focus) {
            let Some((via, face)) = self.sense(me, c, lux) else {
                continue;
            };
            let label = match (via, c.known_as) {
                (Via::Seen, Some(p)) if face => Label::Named(p),
                (Via::Seen, _) if !c.mind || c.species == me.species => {
                    Label::Species(c.species.clone())
                }
                (Via::Seen, _) => Label::UnfamiliarMind,
                _ => Label::Unclear,
            };
            let d = math::hypot(c.x - me.x, c.y - me.y);
            let bearing = math::atan2(c.y - me.y, c.x - me.x)
                .to_degrees()
                .round()
                .rem_euclid(360.0) as u16
                % 360;
            sees.push(Sighting {
                r#ref: self.opaque_ref(c.id),
                via,
                dist_dm: (d * 10.0).round() as u32,
                label,
                bearing_deg: bearing,
            });
        }
        sees.sort_by_key(|s| (s.dist_dm, s.r#ref));
        let more = sees.len().saturating_sub(MAX_SEEN) as u32;
        sees.truncate(MAX_SEEN);
        let crowd = match self.people_here {
            0 => 0,
            1..=9 => 1,
            10..=99 => 2,
            _ => 3,
        };
        Some(PerceptionSlice {
            species: me.species.clone(),
            age_years: me.age_y.floor() as u32,
            ground: self.ground.tile(tx, ty),
            biome: self.ground.biome[ty * GRID + tx],
            medium: me.medium,
            settlement: SettlementKind::of(self.people_here),
            crowd,
            warmth: self.warmth(),
            phase: self.day_phase(sky),
            lux,
            sees,
            more,
        })
    }

    pub(super) fn note(
        &mut self,
        out: &mut Vec<Observation>,
        key: String,
        value: String,
        importance: f64,
    ) {
        if self.noted.get(&key) != Some(&value) {
            self.noted.insert(key.clone(), value.clone());
            out.push(Observation {
                key,
                value,
                minute: self.origin + self.minute,
                importance,
            });
        }
    }

    /// Memory rows of this minute: only values that differ from the last noted one (s10 4.7).
    pub(super) fn observe(&mut self, sky: &dyn PatchSky) -> Vec<Observation> {
        let mut out = Vec::new();
        let Some(slice) = self.perceive(sky) else {
            return out;
        };
        self.note(
            &mut out,
            "here.ground".to_string(),
            format!("{:?}", slice.ground).to_lowercase(),
            0.1,
        );
        self.note(
            &mut out,
            "here.settled".to_string(),
            format!("{:?}", slice.settlement).to_lowercase(),
            0.1,
        );
        self.note(
            &mut out,
            "here.warmth".to_string(),
            slice.warmth.to_string(),
            0.1,
        );
        if let Some(p) = slice.phase {
            self.note(
                &mut out,
                "here.light".to_string(),
                format!("{p:?}").to_lowercase(),
                0.1,
            );
        }
        let mut kinds = BTreeSet::new();
        for s in &slice.sees {
            match &s.label {
                Label::Named(p) => self.note(
                    &mut out,
                    format!("contact.{}", p.0),
                    "alive".to_string(),
                    0.6,
                ),
                Label::UnfamiliarMind => {
                    kinds.insert("unfamiliar_mind".to_string());
                }
                Label::Species(k) => {
                    kinds.insert(k.clone());
                }
                Label::Unclear => {}
            }
        }
        for k in kinds {
            self.note(&mut out, format!("seen.kind.{k}"), "seen".to_string(), 0.2);
        }
        // A dead known contact lying within sight.
        let me = self
            .focus_index()
            .map(|i| (self.creatures[i].x, self.creatures[i].y));
        if let (Some(me), Some(lux)) = (me, slice.lux) {
            let dead: Vec<u64> = self
                .creatures
                .iter()
                .filter(|c| !c.alive && !c.is_focus)
                .filter(|c| {
                    math::hypot(c.x - me.0, c.y - me.1) <= 30.0
                        && lux >= 1.0
                        && !self.blocked(me, (c.x, c.y))
                })
                .filter_map(|c| c.known_as.map(|p| p.0))
                .collect();
            for p in dead {
                self.note(&mut out, format!("contact.{p}"), "dead".to_string(), 0.9);
            }
        }
        out
    }

    /// A living sapient creature seen under an opaque ref becomes a known contact (never renamed).
    /// Returns (creature id, species, age in years, years left).
    pub fn befriend(&mut self, r: u32, person: PersonId) -> SimResult<(u32, String, f64, f64)> {
        let now = self.minute;
        let ids: Vec<(usize, u32)> = self
            .creatures
            .iter()
            .enumerate()
            .filter(|(_, c)| c.alive && c.mind && !c.is_focus)
            .map(|(i, c)| (i, c.id))
            .collect();
        let Some((i, _)) = ids.into_iter().find(|(_, id)| self.opaque_ref(*id) == r) else {
            return Err(SimError::NotAllowed("patch.no_such"));
        };
        let c = &mut self.creatures[i];
        if c.known_as.is_none() {
            c.known_as = Some(person);
        }
        let left = c
            .dies_at
            .map(|d| (d - now).max(0) as f64 / MIN_PER_YEAR)
            .unwrap_or(0.0);
        Ok((c.id, c.species.clone(), c.age_y, left))
    }

    /// Binds a creature to a world person.
    pub fn bind(&mut self, creature: u32, person: PersonId) {
        if let Some(c) = self.creatures.iter_mut().find(|c| c.id == creature) {
            c.known_as = Some(person);
        }
    }

    /// Dead known contacts, for world sync.
    pub fn fallen(&self) -> Vec<PersonId> {
        let mut v: Vec<PersonId> = self
            .creatures
            .iter()
            .filter(|c| !c.alive && !c.is_focus)
            .filter_map(|c| c.known_as)
            .collect();
        v.sort();
        v.dedup();
        v
    }

    pub fn body_alive(&self) -> bool {
        self.focus_index().is_some_and(|i| self.creatures[i].alive)
    }

    /// Living creatures, the focus included.
    pub fn alive(&self) -> usize {
        self.creatures.iter().filter(|c| c.alive).count()
    }

    pub fn walking(&self) -> bool {
        self.target.is_some()
    }

    /// Moves creature `i` by `d` metres along its heading in sub-steps of at most one cell, sliding along walls (s10 4.4).
    pub(super) fn advance(&mut self, i: usize, d: f64) -> bool {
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
    pub(super) fn walk(&mut self, i: usize) {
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
    pub(super) fn detour(&self, i: usize, target: (f64, f64)) -> Vec<(f64, f64)> {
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
