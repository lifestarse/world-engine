//! What lies around a lump: air, ground or water, told in the same words. All numbers come from the place itself
//! (`PlacePhysics`), its weather, and constants of the gases.
use super::Spot;
use crate::engine::Engine;
use crate::surround;
use std::collections::BTreeMap;
use we_body::thermal::p_sat_kpa;
use we_contracts::env::PlacePhysics;
use we_contracts::lump::Bed;
use we_contracts::makeup::{self, Medium};
use we_core::id::SiteId;
use we_core::math;
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_core::units::{R_GAS, ZERO_CELSIUS_K};
use we_laws::{Around, LawsError, Quantity, Units};
use we_sim::sky::{outside_weather, room_air, INDOOR_WIND_M_S};
use we_sim::SiteState;

/// Up to `FINE_DAYS` the air is taken in pieces of 6 h on the absolute clock, so days lived one by one and one skip meet
/// the same pieces.
const CELL_MIN: i64 = 360;
const FINE_DAYS: i64 = 3;
/// Beyond that the pieces grow with the time since the lump was last worked out: at first this many days, then half of that
/// time, and from half a year of the planet on half a year or whole years. The older a thing is, the slower it changes.
const COARSE_DAYS: i64 = 30;
/// Days that are looked at: so many for each `COARSE_DAYS`, but no more than `MOST_SAMPLED` in a piece, each at
/// `DAY_SAMPLES` instants.
const COARSE_SAMPLED: i64 = 2;
const MOST_SAMPLED: i64 = 12;
/// Days of a year that tell the mean of the ground.
const YEAR_SAMPLED: i64 = 6;
/// The frost in the ground comes from so many days before, looked at in so many parts.
const FROST_DAYS: i64 = 90;
const FROST_PARTS: i64 = 6;
const DAY_SAMPLES: i64 = 4;
/// Mass of the air, ground or water that is told, kg. Only ratios matter; the germs in the air are told for this much.
const AROUND_KG: f64 = 1e6;
/// Water that lies open does not get colder than this while it is water, K.
const WATER_FREEZES_K: f64 = 273.15;
/// Below this the formula of the vapour pressure has no value, C.
const LEAST_VAPOUR_C: f64 = -200.0;

/// The word for the pressure. It is not told where there is no air.
pub(super) const PRESS: &str = "press";

/// One row of what lies around, up to `until`.
#[derive(Clone, Debug)]
pub(crate) struct Cell {
    pub until: Instant,
    pub around: Around,
}

/// Pressure of the vapour in air that holds all it can, kPa.
pub(super) fn full_kpa(kelvin: f64) -> f64 {
    p_sat_kpa((kelvin - ZERO_CELSIUS_K).max(LEAST_VAPOUR_C))
}

/// The air of a place at an instant, or the mean of several.
#[derive(Copy, Clone, Debug)]
pub(super) struct Air {
    pub kelvin: f64,
    /// Relative humidity, 0..=1.
    pub rh: f64,
    pub wind: f64,
    pub place: PlacePhysics,
}

impl Air {
    /// Pressure of the vapour in it, kPa.
    pub fn vapour_kpa(&self) -> f64 {
        self.rh * full_kpa(self.kelvin)
    }
}

/// A gas: kg per mol, heat capacity at constant pressure J/(kg K), and the viscosity by Sutherland, Pa s at a temperature K
/// with the constant S, K.
struct Gas {
    kind: &'static str,
    molar: f64,
    cp: f64,
    mu: f64,
    at: f64,
    s: f64,
}

const NITROGEN: Gas = Gas {
    kind: "nitrogen",
    molar: 0.028_013_4,
    cp: 1040.0,
    mu: 1.663e-5,
    at: 273.15,
    s: 107.0,
};
const OXYGEN: Gas = Gas {
    kind: "oxygen",
    molar: 0.031_998_8,
    cp: 918.0,
    mu: 1.919e-5,
    at: 273.15,
    s: 139.0,
};
const CARBON_DIOXIDE: Gas = Gas {
    kind: "carbon_dioxide",
    molar: 0.044_009_5,
    cp: 844.0,
    mu: 1.370e-5,
    at: 273.15,
    s: 222.0,
};
const STEAM: Gas = Gas {
    kind: "steam",
    molar: 0.018_015_3,
    cp: 1872.0,
    mu: 1.12e-5,
    at: 350.0,
    s: 1064.0,
};

impl Gas {
    fn viscosity(&self, kelvin: f64) -> f64 {
        self.mu * math::powf(kelvin / self.at, 1.5) * (self.at + self.s) / (kelvin + self.s)
    }
    /// Heat conductivity by Eucken, W/(m K).
    fn conductivity(&self, kelvin: f64) -> f64 {
        self.viscosity(kelvin) * (self.cp + 1.25 * R_GAS / self.molar)
    }
}

/// Shares by mole of nitrogen, oxygen and carbon dioxide in the dry air: the oxygen is known, the others follow from the
/// gas constant.
fn dry_shares(place: &PlacePhysics) -> [f64; 3] {
    let oxygen = (place.o2_bar / place.pressure_bar).clamp(0.0, 1.0);
    let rest = 1.0 - oxygen;
    let molar = R_GAS / place.r_dry;
    let heavy = (molar - oxygen * OXYGEN.molar - rest * NITROGEN.molar)
        / (CARBON_DIOXIDE.molar - NITROGEN.molar);
    let heavy = heavy.clamp(0.0, rest);
    [rest - heavy, oxygen, heavy]
}

fn word(out: &mut BTreeMap<String, Quantity>, name: &str, value: f64, unit: &str) {
    // The units are written here and are known to the kernel.
    if let Ok(dim) = Units::default().parse(unit) {
        out.insert(name.to_string(), Quantity { value, dim });
    }
}

/// The words that air, ground and water share.
fn words(k: f64, nu: f64, a: f64, swell: f64, wind: f64) -> BTreeMap<String, Quantity> {
    let mut out = BTreeMap::new();
    word(&mut out, "fluid_k", k, "W m^-1 K^-1");
    word(&mut out, "fluid_nu", nu, "m^2 s^-1");
    word(&mut out, "fluid_a", a, "m^2 s^-1");
    word(&mut out, "fluid_swell", swell, "K^-1");
    word(&mut out, "wind", wind, "m s^-1");
    out
}

/// The words of a gas at a temperature and a pressure in Pa: a mixture by shares by mole, `cp` its heat capacity, J/(kg K).
fn gas_words(
    kelvin: f64,
    p: f64,
    mix: &[(&Gas, f64)],
    cp: f64,
    wind: f64,
) -> BTreeMap<String, Quantity> {
    let molar = molar_of(mix);
    let mu: f64 = mix.iter().map(|(g, x)| g.viscosity(kelvin) * x).sum();
    let k: f64 = mix.iter().map(|(g, x)| g.conductivity(kelvin) * x).sum();
    let rho = p * molar / (R_GAS * kelvin);
    let mut told = words(k, mu / rho, k / (rho * cp), 1.0 / kelvin, wind.max(0.0));
    word(&mut told, PRESS, p, "Pa");
    // Fuller's form; the reference is the measured value at 25 C, that of the library too.
    let steam_d = 2.51e-5 * math::powf(kelvin / 298.15, 1.75) * 101_325.0 / p;
    word(&mut told, "steam_D", steam_d, "m^2 s^-1");
    told
}

/// kg per mol of a mixture.
fn molar_of(mix: &[(&Gas, f64)]) -> f64 {
    mix.iter().map(|(g, x)| g.molar * x).sum()
}

/// Heat capacity of a mixture, J/(kg K).
fn cp_of(mix: &[(&Gas, f64)]) -> f64 {
    let heat: f64 = mix.iter().map(|(g, x)| g.molar * x * g.cp).sum();
    heat / molar_of(mix)
}

/// The gases of a mixture, kg in `AROUND_KG` of it.
fn gas_stuff(mix: &[(&Gas, f64)]) -> BTreeMap<String, Quantity> {
    let molar = molar_of(mix);
    let mut stuff = BTreeMap::new();
    for (g, x) in mix {
        word(&mut stuff, g.kind, AROUND_KG * g.molar * x / molar, "kg");
    }
    stuff
}

/// Air at a temperature that holds this vapour. Without air only heat rays act: nothing is told that could dry or rot.
pub(super) fn air_around(
    kelvin: f64,
    vapour_kpa: f64,
    wind: f64,
    place: &PlacePhysics,
    germs: bool,
) -> Around {
    let p = place.pressure_bar * 1e5;
    if !(p > 0.0) {
        // Told as nothing: what is not told would be that of the text.
        let mut stuff = BTreeMap::new();
        word(&mut stuff, NITROGEN.kind, 0.0, "kg");
        word(&mut stuff, OXYGEN.kind, 0.0, "kg");
        return Around {
            kelvin,
            stuff,
            words: words(1e-9, 1.0, 1.0, 0.0, 0.0),
        };
    }
    let steam = (vapour_kpa * 1000.0 / p).clamp(0.0, 1.0);
    let [n, o, c] = dry_shares(place).map(|x| x * (1.0 - steam));
    let mix = [
        (&NITROGEN, n),
        (&OXYGEN, o),
        (&CARBON_DIOXIDE, c),
        (&STEAM, steam),
    ];
    let wet = steam * STEAM.molar / molar_of(&mix);
    let cp = place.cp_j_kg_k * (1.0 - wet) + STEAM.cp * wet;
    let mut told = gas_words(kelvin, p, &mix, cp, wind);
    let rows = makeup::data();
    word(&mut told, "falls_in", rows.falls_in_m_s, "m s^-1");
    let mut stuff = gas_stuff(&mix);
    let germs_kg = if germs {
        rows.air_germs * AROUND_KG
    } else {
        0.0
    };
    word(&mut stuff, "germs", germs_kg, "kg");
    Around {
        kelvin,
        stuff,
        words: told,
    }
}

/// The words of the gas in a fire: the air around, as hot as this. How fast it moves the fire says itself.
pub(super) fn hot_words(
    around: &Around,
    kelvin: f64,
) -> Result<BTreeMap<String, Quantity>, LawsError> {
    let moles = |g: &Gas| around.stuff.get(g.kind).map_or(0.0, |q| q.value / g.molar);
    let gases = [&NITROGEN, &OXYGEN, &CARBON_DIOXIDE, &STEAM];
    let all: f64 = gases.iter().map(|g| moles(g)).sum();
    let p = around.words.get(PRESS).map_or(0.0, |q| q.value);
    if !(p > 0.0 && all > 0.0) {
        return Err(LawsError::why("without air nothing burns"));
    }
    let mix = gases.map(|g| (g, moles(g) / all));
    let mut told = gas_words(kelvin, p, &mix, cp_of(&mix), 0.0);
    told.remove("wind");
    Ok(told)
}

/// What wood makes in the air of a kg of oxygen, kg, as the reaction of dry wood in the book has it.
const BURNT_TO_CO2: f64 = 1.629 / 1.185;
const BURNT_TO_STEAM: f64 = 0.556 / 1.185;
/// Air in a burning room, m/s \[unverified\].
const ROOM_WIND_M_S: f64 = 1.5;

/// The gas in a room that burns: the air of the place, of whose oxygen the fire left this share by mass; where there was
/// less, it is all there. None without air.
pub(super) fn burning_room(place: &PlacePhysics, kelvin: f64, o2: f64) -> Option<Around> {
    let p = place.pressure_bar * 1e5;
    if !(p > 0.0) {
        return None;
    }
    let [n, o, c] = dry_shares(place);
    let dry = [(&NITROGEN, n), (&OXYGEN, o), (&CARBON_DIOXIDE, c)];
    let molar = molar_of(&dry);
    let [n, o, c] = dry.map(|(g, x)| g.molar * x / molar);
    // The gases of the wood come to the air, so the oxygen is a share of more than there was.
    let more = BURNT_TO_CO2 + BURNT_TO_STEAM - 1.0;
    let used = ((o - o2) / (1.0 + o2 * more)).max(0.0);
    let kg = [
        (&NITROGEN, n),
        (&OXYGEN, o - used),
        (&CARBON_DIOXIDE, c + used * BURNT_TO_CO2),
        (&STEAM, used * BURNT_TO_STEAM),
    ];
    let moles: f64 = kg.iter().map(|(g, x)| x / g.molar).sum();
    let mix = kg.map(|(g, x)| (g, x / g.molar / moles));
    let mut words = gas_words(kelvin, p, &mix, cp_of(&mix), ROOM_WIND_M_S);
    word(
        &mut words,
        "falls_in",
        makeup::data().falls_in_m_s,
        "m s^-1",
    );
    Some(Around {
        kelvin,
        stuff: gas_stuff(&mix),
        words,
    })
}

/// Open water, that lies against all of the skin and goes into what is dry. The oxygen in it is told as that of the air above
/// it: the law of Henry stands in the formula.
fn water_around(kelvin: f64, place: &PlacePhysics) -> Around {
    let mut told = words(0.6, 1e-6, 1.4e-7, 2e-4, 0.1);
    word(&mut told, PRESS, place.pressure_bar * 1e5, "Pa");
    word(&mut told, "wets", 1.0, "1");
    let mut stuff = BTreeMap::new();
    word(&mut stuff, "water", AROUND_KG, "kg");
    if !(place.pressure_bar > 0.0) {
        word(&mut stuff, NITROGEN.kind, 0.0, "kg");
        word(&mut stuff, OXYGEN.kind, 0.0, "kg");
    } else {
        let [n, o, c] = dry_shares(place);
        let mix = [(&NITROGEN, n), (&OXYGEN, o), (&CARBON_DIOXIDE, c)];
        let molar: f64 = mix.iter().map(|(g, x)| g.molar * x).sum();
        for (g, x) in mix {
            word(&mut stuff, g.kind, AROUND_KG * g.molar * x / molar, "kg");
        }
    }
    Around {
        kelvin,
        stuff,
        words: told,
    }
}

/// Of the oxygen of the air above, so much is in the air of the earth a grave deep \[unverified\].
const EARTH_OXYGEN: f64 = 0.5;
/// How fast damp earth takes free water in, m/s, and the water activity at which it takes no more: the earth that plants
/// wilt in \[unverified\].
const EARTH_SOAKS_M_S: f64 = 1e-9;
const EARTH_DAMP: f64 = 0.989;

/// Earth over a thing: heat goes slowly, the air in its pores has less oxygen than that above it, and it takes in what
/// water runs free. The air in it is full of vapour, so nothing dries there.
fn ground_around(kelvin: f64, place: &PlacePhysics) -> Around {
    let mut told = words(1.0, 1e-6, 5e-7, 0.0, 0.0);
    word(&mut told, PRESS, place.pressure_bar * 1e5, "Pa");
    word(&mut told, "soaks", EARTH_SOAKS_M_S, "m s^-1");
    word(&mut told, "damp", EARTH_DAMP, "1");
    let mut stuff = BTreeMap::new();
    let oxygen = if place.pressure_bar > 0.0 {
        EARTH_OXYGEN * dry_shares(place)[1]
    } else {
        0.0
    };
    let rest = 1.0 - oxygen;
    let molar = oxygen * OXYGEN.molar + rest * NITROGEN.molar;
    word(
        &mut stuff,
        NITROGEN.kind,
        AROUND_KG * rest * NITROGEN.molar / molar,
        "kg",
    );
    word(
        &mut stuff,
        OXYGEN.kind,
        AROUND_KG * oxygen * OXYGEN.molar / molar,
        "kg",
    );
    Around {
        kelvin,
        stuff,
        words: told,
    }
}

/// What lies around a thing that is cooked, smoked or warmed. `rh_kpa` is the pressure of the vapour in the air of the
/// place. Water without a temperature of its own boils at the pressure of the place. A temperature that nobody knows is
/// no number; who runs it asks for that first.
pub(crate) fn medium(place: &PlacePhysics, m: &Medium, rh_kpa: f64) -> Around {
    if m.around == "water" {
        let boils = || we_sky::weather::physics::saturation_temp_k(place.pressure_bar * 1000.0);
        return water_around(m.kelvin.unwrap_or_else(boils), place);
    }
    let kelvin = m.kelvin.unwrap_or(f64::NAN);
    air_around(kelvin, rh_kpa, INDOOR_WIND_M_S, place, false)
}

/// Means over a stretch, and how far the temperature strays from its mean.
struct Climate {
    air: Air,
    stray_k: f64,
}

impl<S: EventStore> Engine<S> {
    /// The air at a spot at an instant. None = the weather or the pressure is unknown.
    pub(super) fn spot_air(&self, spot: &Spot, at: Instant) -> Option<Air> {
        let s = self.st.sites.get(spot.site)?;
        let place = self.or.place(&self.st, s.lat, s.lon, at)?;
        let (air_c, rh, wind) = if spot.indoors {
            // The air of the larder too, so a loaf in a hand and one on the shelf lie in the same.
            let r = room_air(&self.st, &self.or, spot.site, at)?;
            let rh = r.vapour_kpa / full_kpa(r.kelvin);
            (r.kelvin - ZERO_CELSIUS_K, rh, r.wind)
        } else {
            let w = outside_weather(&self.st, &self.or, spot.site, at)?;
            let wind = match spot.bed {
                // Air goes through a heap of stones, but no wind.
                Bed::Stones => w.wind_m_s.min(INDOOR_WIND_M_S),
                Bed::Open | Bed::Ground => w.wind_m_s,
            };
            (w.air_c, w.rh, wind)
        };
        let known = air_c.is_finite() && rh.is_finite() && wind.is_finite();
        known.then(|| Air {
            kelvin: air_c + ZERO_CELSIUS_K,
            rh: rh.clamp(0.0, 1.0),
            wind: wind.max(0.0),
            place,
        })
    }

    /// The climate of a spot from `from` to `to`, by `DAY_SAMPLES` instants of each of `days` days that stand evenly in it.
    fn spot_climate(&self, spot: &Spot, from: Instant, to: Instant, days: i64) -> Option<Climate> {
        let day = self.st.sites.get(spot.site)?.local_day.len.as_ms();
        let part = to.since(from).as_ms() / (2 * days);
        let mut seen = Vec::new();
        for d in 0..days {
            let middle = from + Span::ms(part * (2 * d + 1));
            for k in 0..DAY_SAMPLES {
                let off = day / (2 * DAY_SAMPLES) * (2 * k + 1 - DAY_SAMPLES);
                let at = (middle + Span::ms(off)).clamp(from, to);
                seen.push(self.spot_air(spot, at)?);
            }
        }
        let n = seen.len() as f64;
        let mean = |f: &dyn Fn(&Air) -> f64| seen.iter().map(f).sum::<f64>() / n;
        let kelvin = mean(&|a| a.kelvin);
        let bent = mean(&|a| (a.kelvin - kelvin) * (a.kelvin - kelvin));
        let place = seen.first()?.place;
        Some(Climate {
            air: Air {
                kelvin,
                rh: mean(&|a| a.rh),
                wind: mean(&|a| a.wind),
                place: place.at_pressure(mean(&|a| a.place.pressure_bar)),
            },
            stray_k: math::sqrt(bent.max(0.0)),
        })
    }

    /// One year of the planet, or of the bare place; never shorter than a coarse piece.
    fn planet_year(&self) -> Span {
        let model = self.or.model.as_ref();
        let year_s = model.map_or(self.or.bare.year_s, |m| m.sky.year_s());
        let least = Span::std_days(COARSE_DAYS);
        Span::from_seconds_f64(year_s).map_or(least, |y| y.max(least))
    }

    /// Whether anything lives here whose germs could be in the air.
    fn air_has_life(&self, s: &SiteState) -> bool {
        let planet = self.or.model.as_ref();
        s.population > 0 || planet.is_some_and(|m| m.biosphere.is_some() || m.conditions.has_life)
    }

    /// Temperature of the open water of a site, K; None = the world does not know it.
    fn water_kelvin(&self, s: &SiteState, at: Instant) -> Option<f64> {
        let model = self.or.model.as_ref()?;
        let wx = we_sim::EngineWeather::from_model(model, self.st.epoch)
            .under(self.or.cataclysm.clone());
        let point = we_sky::weather::engine::WeatherPoint::new(s.lat, s.lon);
        let hpa = wx.engine.site(point).ok()?.p_s_hpa;
        let hydro = surround::hydro_of(&model.planet, s.lat, s.lon)?;
        let depth = we_environ::water::body_depth(&hydro, &model.planet.channel_law()).ok()?;
        let hour = wx.base.weather_hour_index(at);
        let (mut i, _) = surround::temp_window(hour, depth, hpa);
        let mut rows = Vec::new();
        while i <= hour {
            let n = ((hour - i + 1) as usize).min(surround::WEATHER_CHUNK_H);
            for (h, j) in wx.hours(s.lat, s.lon, i, n).ok()?.iter().zip(i..) {
                let flux = wx.flux_ratio_of_hour(j);
                if !(flux.is_finite() && flux > 0.0) {
                    return None;
                }
                rows.push((we_environ::weather::WeatherHour::from(h), flux));
            }
            i += n as i64;
        }
        let state = surround::water_temp_of(&rows, depth).ok()?;
        let c = state.valid_c().filter(|c| c.is_finite())?;
        Some(c + ZERO_CELSIUS_K)
    }

    /// The ground of a site: the mean of its year.
    fn site_ground(&self, spot: &Spot, s: &SiteState, at: Instant) -> Option<Around> {
        let place = self.or.place(&self.st, s.lat, s.lon, at)?;
        let known = s.hazard_site.as_ref().map(|h| h.t_mean_c);
        let kelvin = match known.filter(|c| c.is_finite()) {
            Some(c) => c + ZERO_CELSIUS_K,
            None => {
                let open = Spot {
                    indoors: false,
                    ..*spot
                };
                let year = self.spot_climate(&open, at, at + self.planet_year(), YEAR_SAMPLED)?;
                year.air.kelvin
            }
        };
        Some(ground_around(kelvin, &place))
    }

    /// How deep the open ground of a site is frozen, m, by the frost of the days before. None = the weather is unknown.
    pub(crate) fn frost_m(&self, site: SiteId, at: Instant) -> Option<f64> {
        let open = Spot {
            site,
            indoors: false,
            bed: Bed::Open,
            wet: false,
        };
        let days = FROST_DAYS / FROST_PARTS;
        let mut cold = 0.0_f64;
        for part in (0..FROST_PARTS).rev() {
            let to = at - Span::std_days(days * part);
            let air = self
                .spot_climate(&open, to - Span::std_days(days), to, 1)?
                .air;
            // A thaw takes back what the frost did, and no more.
            cold = (cold + (WATER_FREEZES_K - air.kelvin) * days as f64).max(0.0);
        }
        Some(we_environ::ground::frost_depth_m(cold))
    }

    /// Length of the piece that begins so long after the lump was last worked out.
    fn coarse_piece(&self, after: Span) -> Span {
        let year = self.planet_year();
        let half = after.as_ms() / 2;
        let piece = if half >= year.as_ms() {
            half / year.as_ms() * year.as_ms()
        } else if half >= year.as_ms() / 2 {
            year.as_ms() / 2
        } else {
            half
        };
        Span::ms(piece).max(Span::std_days(COARSE_DAYS))
    }

    /// Rows of what lies around from one instant to another. Err = the rows up to the first instant that is unknown, and
    /// that instant.
    pub(crate) fn around(
        &self,
        spot: &Spot,
        from: Instant,
        to: Instant,
    ) -> Result<Vec<Cell>, (Vec<Cell>, Instant)> {
        let mut out = Vec::new();
        if from >= to {
            return Ok(out);
        }
        let Some(s) = self.st.sites.get(spot.site) else {
            return Err((out, from));
        };
        if spot.bed == Bed::Ground {
            let Some(around) = self.site_ground(spot, s, from) else {
                return Err((out, from));
            };
            out.push(Cell { until: to, around });
            return Ok(out);
        }
        let germs = self.air_has_life(s);
        let span = to.since(from);
        if span > Span::std_days(FINE_DAYS) {
            return self.coarse_cells(spot, s, germs, from, to);
        }
        if spot.wet {
            // Water follows the weather slowly: one row, by its middle.
            let middle = from + Span::ms(span.as_ms() / 2);
            let Some(place) = self.or.place(&self.st, s.lat, s.lon, middle) else {
                return Err((out, from));
            };
            let by_air = || {
                let day = self.spot_climate(spot, from, to, 1)?;
                Some(day.air.kelvin.max(WATER_FREEZES_K))
            };
            let Some(kelvin) = self.water_kelvin(s, middle).or_else(by_air) else {
                return Err((out, from));
            };
            out.push(Cell {
                until: to,
                around: water_around(kelvin, &place),
            });
            return Ok(out);
        }
        let mut at = from;
        while at < to {
            let cell = at.minute().0.div_euclid(CELL_MIN);
            let start = Instant::at_minute(cell * CELL_MIN);
            // Outdoors the middle of the piece; the air of a dwelling is a mean of the day before its start.
            let asked = if spot.indoors {
                start
            } else {
                start + Span::minutes(CELL_MIN / 2)
            };
            let Some(a) = self.spot_air(spot, asked) else {
                return Err((out, at));
            };
            at = (start + Span::minutes(CELL_MIN)).min(to);
            out.push(Cell {
                until: at,
                around: air_around(a.kelvin, a.vapour_kpa(), a.wind, &a.place, germs),
            });
        }
        Ok(out)
    }

    /// Long stretches: each piece is a colder and a warmer half, one standard deviation off the mean, because rot does not
    /// go evenly with the temperature.
    fn coarse_cells(
        &self,
        spot: &Spot,
        s: &SiteState,
        germs: bool,
        from: Instant,
        to: Instant,
    ) -> Result<Vec<Cell>, (Vec<Cell>, Instant)> {
        let mut out = Vec::new();
        let mut at = from;
        while at < to {
            let piece = self.coarse_piece(at.since(from)).min(to.since(at));
            let end = at + piece;
            let days = COARSE_SAMPLED * piece.as_ms() / Span::std_days(COARSE_DAYS).as_ms();
            let days = days.clamp(COARSE_SAMPLED, MOST_SAMPLED);
            let Some(c) = self.spot_climate(spot, at, end, days) else {
                return Err((out, at));
            };
            let quarter = Span::ms(end.since(at).as_ms() / 4);
            let half = at + quarter + quarter;
            let water = [at + quarter, half + quarter]
                .map(|t| spot.wet.then(|| self.water_kelvin(s, t)).flatten());
            let halves = [(half, -c.stray_k, water[0]), (end, c.stray_k, water[1])];
            for (until, off, water) in halves {
                let a = Air {
                    kelvin: c.air.kelvin + off,
                    ..c.air
                };
                let around = if spot.wet {
                    let kelvin = water.unwrap_or(a.kelvin.max(WATER_FREEZES_K));
                    water_around(kelvin, &a.place)
                } else {
                    air_around(a.kelvin, a.vapour_kpa(), a.wind, &a.place, germs)
                };
                out.push(Cell { until, around });
            }
            at = end;
        }
        Ok(out)
    }
}
