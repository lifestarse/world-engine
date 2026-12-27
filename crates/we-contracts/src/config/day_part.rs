use super::*;

impl Default for PerceptionConfig {
    fn default() -> Self {
        PerceptionConfig {
            attention_carry_bonus: 0.5,
            attention_class: [
                ("threat", 6u8),
                ("focus", 5),
                ("moving", 4),
                ("addressed", 3),
                ("named", 3),
                ("familiar", 2),
                ("new", 1),
            ]
            .iter()
            .map(|(k, v)| ((*k).to_string(), *v))
            .collect(),
            meets_by_relation: 10,
            recog_close_div: 200.0,
        }
    }
}

impl Default for FightConfig {
    fn default() -> Self {
        let dv = [
            ("strike", "strike"),
            ("shove", "strike"),
            ("guard", "guard"),
            ("step", "rush"),
            ("run", "rush"),
            ("drag", "drag_1m"),
            ("bandage", "bandage"),
            ("tourniquet", "tourniquet"),
            ("stand", "stand"),
            ("grab", "take"),
            ("signal", "syllable"),
            ("swim", "whole_step"),
            ("draw_weapon", "draw_weapon"),
            ("stow_weapon", "stow_weapon"),
        ];
        FightConfig {
            defense_dis_ranged_as_advantage: 1,
            duration_verbs: dv
                .iter()
                .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
                .collect(),
            self_wound_lethality: [0.0, 0.05, 0.15, 0.35, 0.6, 0.9],
            round_s: crate::fight::ROUND_S,
        }
    }
}

impl Default for LayoutConfig {
    fn default() -> Self {
        LayoutConfig {
            floors_town: Some(5),
            floors_big_city: Some(9),
        }
    }
}

impl Default for ResidentsConfig {
    fn default() -> Self {
        ResidentsConfig {
            flats_per_floor: Some(4),
            per_flat_mean: Some(2.5),
        }
    }
}

impl Default for PlacesConfig {
    fn default() -> Self {
        use PlaceKind::*;
        // s09 [NEW] defaults list (§8.4 proposals). Field and Forest are absent on purpose: their cover comes from
        // the biome canopy and hide = floor(area/1e4 * STEMS_PER_HA * cover) (s09 3.1.9), computed by we-space.
        let table: [(PlaceKind, u32, f64); 13] = [
            (Room, 2, 0.2),
            (Hall, 1, 0.1),
            (Stairs, 1, 0.1),
            (Yard, 4, 0.3),
            (Street, 10, 0.1),
            (Shop, 4, 0.2),
            (Cafe, 6, 0.3),
            (Market, 30, 0.4),
            (Station, 10, 0.2),
            (Pier, 6, 0.2),
            (Clinic, 4, 0.2),
            (Work, 6, 0.3),
            (Water, 0, 0.0),
        ];
        PlacesConfig {
            hide_spots: table.iter().map(|(k, h, _)| (*k, *h)).collect(),
            cover: table.iter().map(|(k, _, c)| (*k, *c)).collect(),
            hours: [
                (PlaceKind::Station, (5, 24)),
                (PlaceKind::Market, (6, 14)),
                (PlaceKind::Clinic, (8, 18)),
            ]
            .into_iter()
            .collect(),
        }
    }
}

impl Default for TransportConfig {
    fn default() -> Self {
        let m = |kmh: Option<f64>, cap: u32, sched: Option<(u32, u32, u32)>, fare: Option<u32>| {
            TransportMode {
                kmh,
                capacity: Some(cap),
                interval_min: sched.map(|s| s.0),
                first_min: sched.map(|s| s.1),
                last_min: sched.map(|s| s.2),
                fare_permille: fare,
            }
        };
        TransportConfig {
            modes: [
                ("bus", m(Some(20.0), 60, Some((15, 330, 1380)), Some(1))),
                ("train", m(None, 600, Some((60, 300, 1380)), Some(5))),
                ("ferry", m(Some(15.0), 100, Some((60, 360, 1260)), Some(3))),
                ("boat", m(Some(5.0), 4, None, None)),
                ("cart", m(None, 4, None, None)),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        }
    }
}

impl Default for EnvConfig {
    fn default() -> Self {
        EnvConfig { mud_rain_mm: None }
    }
}

/// The only copy of the hazard key rules: `WorldConfig` and the hazard engine's own parameters both call it.
impl Validate for HazardsConfig {
    fn validate(&self) -> Vec<ConfigError> {
        let mut e = Vec::new();
        if let Some(x) = self.grain_demand_elasticity {
            if !(x.is_finite() && x < 0.0) {
                e.push(ConfigError::new(
                    "hazards.grain_demand_elasticity",
                    InvalidReason::Other("finite and negative"),
                ));
            } else if x > -MIN_GRAIN_ELASTICITY {
                e.push(ConfigError::new(
                    "hazards.grain_demand_elasticity",
                    InvalidReason::Other("at most -0.01"),
                ));
            }
        }
        e
    }
    fn pending(&self) -> Vec<PendingKey> {
        let mut p = Vec::new();
        if self.grain_demand_elasticity.is_none() {
            p.push(PendingKey {
                key: "hazards.grain_demand_elasticity",
                why: "grain price response to famine",
            });
        }
        p
    }
}

impl Default for OffscreenConfig {
    fn default() -> Self {
        OffscreenConfig {
            care: CareLevel::Basic,
            nutrition: 1.0,
            offscreen_fed: true,
        }
    }
}

impl Default for SceneConfig {
    fn default() -> Self {
        SceneConfig {
            day_phase_bounds: [0.2, 0.3, 0.7, 0.8],
            step_s: crate::scene::DEFAULT_STEP_S,
            calm_step_s: crate::scene::DEFAULT_CALM_STEP_S,
            can_min: crate::scene::CAN_MIN,
            can_max: crate::scene::CAN_MAX,
        }
    }
}

impl SceneConfig {
    /// Day part of a share of the local day [0, 1).
    pub fn day_part(&self, share: f64) -> DayPart {
        let b = self.day_phase_bounds;
        if share < b[0] || share >= b[3] {
            DayPart::Night
        } else if share < b[1] {
            DayPart::Morning
        } else if share < b[2] {
            DayPart::Day
        } else {
            DayPart::Evening
        }
    }
}

impl Validate for WorldConfig {
    fn validate(&self) -> Vec<ConfigError> {
        let mut e = self.body.validate();
        rules::range(
            &mut e,
            "perception.attention_carry_bonus",
            self.perception.attention_carry_bonus,
            0.0,
            10.0,
        );
        rules::positive(
            &mut e,
            "perception.recog_close_div",
            self.perception.recog_close_div,
        );
        for x in self.fight.self_wound_lethality {
            rules::share(&mut e, "fight.self_wound_lethality", x);
        }
        if self
            .fight
            .self_wound_lethality
            .windows(2)
            .any(|w| w[0] > w[1])
        {
            e.push(ConfigError::new(
                "fight.self_wound_lethality",
                InvalidReason::Other("not ascending"),
            ));
        }
        rules::positive(&mut e, "fight.round_s", self.fight.round_s);
        if let Some(x) = self.space.residents.per_flat_mean {
            rules::positive(&mut e, "space.residents.per_flat_mean", x);
        }
        for v in self.space.places.cover.values() {
            rules::share(&mut e, "space.places.cover", *v);
        }
        for (a, b) in self.space.places.hours.values() {
            if a >= b || *b > 24 {
                e.push(ConfigError::new(
                    "space.places.hours",
                    InvalidReason::Other("0 <= from < to <= 24"),
                ));
            }
        }
        for m in self.space.transport.modes.values() {
            if let Some(k) = m.kmh {
                rules::positive(&mut e, "space.transport.kmh", k);
            }
            if let (Some(f), Some(l)) = (m.first_min, m.last_min) {
                if f > l || l > 1440 {
                    e.push(ConfigError::new(
                        "space.transport.last_min",
                        InvalidReason::Other("first <= last <= 1440"),
                    ));
                }
            }
            if m.interval_min == Some(0) {
                e.push(ConfigError::new(
                    "space.transport.interval_min",
                    InvalidReason::Negative,
                ));
            }
        }
        if let Some(x) = self.env.mud_rain_mm {
            rules::positive(&mut e, "env.mud_rain_mm", x);
        }
        if let Some(x) = self.fire.crackle_db_1m {
            rules::range(&mut e, "fire.crackle_db_1m", x, 0.0, 200.0);
        }
        e.extend(self.hazards.validate());
        rules::range(&mut e, "daily.nutrition", self.daily.nutrition, 0.0, 2.0);
        if let Some(x) = self.law.fine_share {
            rules::share(&mut e, "law.fine_share", x);
        }
        let b = self.scene.day_phase_bounds;
        for x in b {
            rules::share(&mut e, "scene.day_phase_bounds", x);
        }
        if b.windows(2).any(|w| w[0] >= w[1]) {
            e.push(ConfigError::new(
                "scene.day_phase_bounds",
                InvalidReason::Other("strictly ascending"),
            ));
        }
        rules::positive(&mut e, "scene.step_s", self.scene.step_s);
        rules::positive(&mut e, "scene.calm_step_s", self.scene.calm_step_s);
        if self.scene.can_min == 0 || self.scene.can_min > self.scene.can_max {
            e.push(ConfigError::new(
                "scene.can_min",
                InvalidReason::Other("1 <= can_min <= can_max"),
            ));
        }
        if !self.tech.errors().is_empty() {
            e.push(ConfigError::new(
                "tech",
                InvalidReason::Other("invalid tech config"),
            ));
        }
        e
    }
    fn pending(&self) -> Vec<PendingKey> {
        let mut p = self.body.pending();
        p.extend(self.hazards.pending());
        let mut add = |none: bool, key: &'static str, why: &'static str| {
            if none {
                p.push(PendingKey { key, why });
            }
        };
        add(
            self.space.layout.floors_town.is_none(),
            "space.layout.floors_town",
            "storeys of town buildings",
        );
        add(
            self.space.layout.floors_big_city.is_none(),
            "space.layout.floors_big_city",
            "storeys of big-city buildings",
        );
        add(
            self.space.residents.flats_per_floor.is_none(),
            "space.residents.flats_per_floor",
            "flats per storey",
        );
        add(
            self.space.residents.per_flat_mean.is_none(),
            "space.residents.per_flat_mean",
            "household size",
        );
        add(
            self.space.places.hide_spots.is_empty(),
            "space.places.hide_spots",
            "hiding spots per place kind (s09 table 8.4)",
        );
        add(
            self.space.places.cover.is_empty(),
            "space.places.cover",
            "cover share per place kind (s09 table 8.4)",
        );
        add(
            self.space.places.hours.is_empty(),
            "space.places.hours",
            "opening hours of public places",
        );
        add(
            self.space.transport.modes.is_empty(),
            "space.transport.modes",
            "transport speeds, seats, schedules and fares",
        );
        add(
            self.env.mud_rain_mm.is_none(),
            "env.mud_rain_mm",
            "rain that turns earth to mud",
        );
        add(
            self.fire.crackle_db_1m.is_none(),
            "fire.crackle_db_1m",
            "sound level of a fire at 1 m",
        );
        add(
            self.law.death_penalty.is_none(),
            "law.death_penalty",
            "world default for capital punishment",
        );
        add(
            self.law.fine_share.is_none(),
            "law.fine_share",
            "share of property taken as a fine",
        );
        p.sort_by(|a, b| a.key.cmp(b.key));
        p
    }
}

/// Map an old dotted key; 'body.*' and 'perception.*' keep their path with dots after the section joined by '_'.
pub fn map_key(old: &str) -> Option<String> {
    if let Some((_, new)) = KEY_MAP.iter().find(|(o, _)| *o == old) {
        return Some((*new).to_string());
    }
    for sec in ["body.", "perception.", "fight."] {
        if let Some(rest) = old.strip_prefix(sec) {
            return Some(format!("{sec}{}", rest.replace('.', "_")));
        }
    }
    None
}
