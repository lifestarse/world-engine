//! Lifespans and deaths (w1 3.4), and how the species of a person bends the human tables of this crate.
//!
//! Every table here is in human years. `PersonKind` reads it for the body of another species: the same maturity on
//! both scales. A life ends by the mortality of its people (`life_table`), so many children die.
use crate::det::{person_id, stream, D_LIFE};
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::origin::GEN_MOTHER_Y;
use crate::sky::{RoomWarmth, HEARTH_C};
use crate::state::{PersonCore, Relation, SiteState, WorldState};
use crate::vital::{FERTILE_FROM_Y, FERTILE_TO_Y};
use std::sync::LazyLock;
use we_body::profile::{population_params, HeatEnds, PopulationParams, FOOD_MAX};
use we_contracts::genesis::{can_use_fire, TechTier};
use we_contracts::keys::{SpeciesId, HUMAN_SPECIES};
use we_contracts::scales::{Habitat, Sex};
use we_contracts::world::SpeciesProfile;
use we_core::gap::Gap;
use we_core::id::{PersonId, SiteId, WorldSeed};
use we_core::math;
use we_core::time::{Instant, MINUTES_PER_YEAR};
use we_cosmos::life::biology::Timing;
use we_cosmos::life::service::{profile_sexes, timing_of};
use we_cosmos::life::species::{human_profile, is_template, HUMAN};
use we_society::people::{self, Siler};

/// The oldest age a human may be made with, years. Another species: `PersonKind::max_age_y`.
pub const MAX_HUMAN_AGE_Y: f64 = 120.0;
/// The oldest kin a new household has, human years: older than that is no longer alive (we-world `HH_MAX_AGE`).
const KIN_MAX_Y: f64 = 85.0;

/// Mass and warm limit of the template, the unit of `mass_k` and `heat_shift_c`.
static TEMPLATE: LazyLock<(f64, f64)> = LazyLock::new(|| {
    let h = human_profile();
    (h.mass_kg, h.t_max_c)
});
/// \[NEW\] Air in which a bare human at rest begins to feel cold, C.
const BARE_COLD_C: f64 = 28.0;

/// \[NEW\] How the species of a person differs from the human tables of this crate.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PersonKind {
    pub timing: Timing,
    /// Typical adult mass over the template's (70 kg).
    pub mass_k: f64,
    /// Degrees by which the species' warm limit lies above the template's, >= 0. Never negative: what warmth does to a
    /// species of the cold is not modelled, it bears it as a human does \[unverified\].
    pub heat_shift_c: f64,
    /// \[NEW\] The two ends of what the species lives in (`PopulationParams::shift_at`); None = the template.
    pub heat_ends: Option<HeatEnds>,
    /// \[NEW\] What the fur of the species keeps off, clo.
    pub coat_clo: f64,
    /// Every body of the species bears (Hermaphrodite, Unisex, Swarm, Colony).
    pub one_sex: bool,
    /// \[NEW\] The people make fire: their homes can have a hearth.
    pub fire: bool,
}

impl PersonKind {
    /// \[NEW\] Mass of a grown one, kg.
    pub(crate) fn mass_kg(&self) -> f64 {
        self.mass_k * TEMPLATE.0
    }
    pub fn human() -> PersonKind {
        PersonKind {
            timing: Timing::of(&HUMAN),
            mass_k: 1.0,
            heat_shift_c: 0.0,
            heat_ends: None,
            coat_clo: 0.0,
            one_sex: false,
            fire: true,
        }
    }

    pub fn of(p: &SpeciesProfile) -> PersonKind {
        if is_template(p) {
            return PersonKind::human();
        }
        PersonKind {
            timing: timing_of(p),
            mass_k: p.mass_kg / TEMPLATE.0,
            heat_shift_c: (p.t_max_c - TEMPLATE.1).max(0.0),
            heat_ends: Some(HeatEnds {
                cold_c: BARE_COLD_C,
                cold_shift_c: 0.0,
                warm_c: p.t_max_c,
            }),
            coat_clo: p.coat_clo,
            one_sex: profile_sexes(p).len() == 1,
            fire: p.fire && p.habitat != Habitat::Water,
        }
    }

    /// \[NEW\] What a body of the species has of it, all else as a human has it.
    pub fn body_of_kind(&self) -> PopulationParams {
        PopulationParams {
            mass_k: self.mass_k,
            heat_shift_c: self.heat_shift_c,
            heat_ends: self.heat_ends,
            coat_clo: self.coat_clo,
            ..PopulationParams::default()
        }
    }

    /// \[NEW\] How the species keeps a room: with a fire or without, and at the air that is to it what `HEARTH_C` is to a
    /// human.
    pub fn warmth(&self) -> RoomWarmth {
        RoomWarmth {
            fire: self.fire,
            wood: 1.0,
            keep_c: self.body_of_kind().real_c(HEARTH_C),
        }
    }

    /// \[NEW\] The same people in an air of this oxygen and whole pressure, bar: where no flame lives nobody makes fire.
    #[must_use]
    pub fn in_air(self, o2_bar: f64, pressure_bar: f64) -> PersonKind {
        PersonKind {
            fire: can_use_fire(self.fire, Habitat::Land, o2_bar, pressure_bar),
            ..self
        }
    }

    /// Same maturity on both scales: 0, teen, adult, old and life of the template against those of the species.
    fn knots(&self) -> [(f64, f64); 5] {
        let (h, t) = (Timing::of(&HUMAN), self.timing);
        // A profile promises only maturity < life: "old" (0.8 life) may lie before maturity. It is then the
        // middle between them.
        let old = if t.old_y > t.adult_y {
            t.old_y
        } else {
            (t.adult_y + t.life_y) / 2.0
        };
        [
            (0.0, 0.0),
            (h.teen_y, t.teen_y),
            (h.adult_y, t.adult_y),
            (h.old_y, old),
            (h.life_y, t.life_y),
        ]
    }

    /// Human years to years of the species.
    pub fn years(&self, human_y: f64) -> f64 {
        if self.timing.template {
            human_y
        } else {
            along(&self.knots(), human_y)
        }
    }

    /// Years of the species to human years, the inverse of `years`.
    pub fn human_years(&self, y: f64) -> f64 {
        if self.timing.template {
            y
        } else {
            along(&self.knots().map(|(a, b)| (b, a)), y)
        }
    }

    /// The oldest age somebody of the species may be made with, its own years.
    pub fn max_age_y(&self) -> f64 {
        self.years(MAX_HUMAN_AGE_Y)
    }

    /// Length of the fertile window over the human 29 years.
    pub fn pace(&self) -> f64 {
        if self.timing.template {
            1.0
        } else {
            (self.years(FERTILE_TO_Y) - self.years(FERTILE_FROM_Y))
                / (FERTILE_TO_Y - FERTILE_FROM_Y)
        }
    }

    /// The sex of a body for a drawn one: in a species of one sex everybody bears.
    pub fn body_sex(&self, drawn: Sex) -> Sex {
        if self.one_sex {
            Sex::Female
        } else {
            drawn
        }
    }

    /// In a species of one sex a word that means a man has no body.
    pub fn relation(&self, r: Relation) -> Relation {
        if !self.one_sex {
            return r;
        }
        match r {
            Relation::Father => Relation::Mother,
            Relation::Brother => Relation::Sister,
            Relation::Grandfather => Relation::Grandmother,
            Relation::Husband | Relation::Wife => Relation::Partner,
            Relation::Son => Relation::Daughter,
            Relation::Grandson => Relation::Granddaughter,
            x => x,
        }
    }

    /// Whether `bearer` can have a child of `other`.
    pub fn can_beget(&self, bearer: Sex, other: Sex) -> bool {
        self.one_sex || (bearer == Sex::Female && other == Sex::Male)
    }
}

/// Piecewise linear through the knots; the last piece goes on beyond them.
fn along(k: &[(f64, f64); 5], x: f64) -> f64 {
    let i = (1..4).find(|i| x < k[*i].0).unwrap_or(4);
    let ((x0, y0), (x1, y1)) = (k[i - 1], k[i]);
    y0 + (x - x0) * (y1 - y0) / (x1 - x0)
}

/// \[NEW\] The profile of a species in the biosphere of the world's planet. Ok(None) = the human card applies: the
/// template human, no species, or a bare world (no planet model). Err = the biosphere does not list the species.
pub fn species_profile(
    or: &WorldOracles,
    id: Option<SpeciesId>,
) -> Result<Option<&SpeciesProfile>, Gap> {
    let Some(id) = id.filter(|id| *id != HUMAN_SPECIES) else {
        return Ok(None);
    };
    let Some(model) = or.model.as_ref() else {
        return Ok(None);
    };
    match model.biosphere.as_ref().and_then(|b| b.species(id)) {
        Some(p) => Ok(Some(p)),
        None => {
            Err(Gap::new("world.dispatch.species").about(format!("{id:?}: not in the biosphere")))
        }
    }
}

/// \[NEW\] The kind of a species; the error is that of `species_profile`.
pub fn kind_of(or: &WorldOracles, id: Option<SpeciesId>) -> Result<PersonKind, Gap> {
    Ok(species_profile(or, id)?.map_or_else(PersonKind::human, PersonKind::of))
}

/// \[NEW\] `kind_of` for readers of a person who exists: the missing species was reported when he was made
/// (`WorldState::add_person_at`), and he has a human body.
pub fn kind_or_human(or: &WorldOracles, id: Option<SpeciesId>) -> PersonKind {
    kind_of(or, id).unwrap_or_else(|_| PersonKind::human())
}

/// \[NEW\] The age of a person in the years of a human of the same maturity, for the tables made for humans.
pub fn human_age(or: &WorldOracles, core: &PersonCore, at: Instant) -> f64 {
    kind_or_human(or, core.species)
        .human_years(core.age_years(at))
        .min(MAX_HUMAN_AGE_Y)
}

/// \[NEW\] \[unverified\] Age up to which a child is tended, human years: it does not shop, cook or go anywhere by itself.
pub(crate) const TENDED_Y: f64 = 6.0;

/// \[NEW\] A child too small to look after itself: its household feeds, waters and washes it, and it decides nothing.
pub fn tended(or: &WorldOracles, core: &PersonCore, at: Instant) -> bool {
    human_age(or, core, at) < TENDED_Y
}

/// The first minute in `(after, until]` at which one of the small children the queue would run is small no longer
/// (`tended`). A slice ends there, for who has turns of his own is settled at the start of each (`agents::run_npcs`).
pub(crate) fn next_grown(
    st: &WorldState,
    or: &WorldOracles,
    after: Instant,
    until: Instant,
) -> Option<Instant> {
    let small = |core: &PersonCore, at: i64| tended(or, core, Instant::at_minute(at));
    let grows = |(_, p): (PersonId, &crate::state::Person)| {
        let active = |s: &SiteState| s.lod == we_core::sched::Lod::Active;
        let (mut from, mut to) = (after.minute().0, until.minute().0);
        let npc = p.core.alive && p.control == crate::state::ControlKind::Npc;
        let runs = npc && small(&p.core, from) && st.sites.get(p.core.site).is_some_and(active);
        if !runs || small(&p.core, to) {
            return None;
        }
        while to - from > 1 {
            let mid = from + (to - from) / 2;
            if small(&p.core, mid) {
                from = mid;
            } else {
                to = mid;
            }
        }
        Some(Instant::at_minute(to))
    };
    st.people.living().filter_map(grows).min()
}

/// \[NEW\] The food stock of the country of a site in the year of `at`, months. None = not known.
pub fn food_stock(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Option<f64> {
    let polity = st.sites.get(site)?.polity?;
    or.polity_facts(polity, at.year())
        .ok()?
        .food_months
        .filter(|m| m.is_finite())
        .map(|m| m.clamp(0.0, FOOD_MAX))
}

/// \[NEW\] What the bodies of a site have in common: those of one country are of one stature.
pub fn population_of(
    seed: WorldSeed,
    site: &SiteState,
    kind: &PersonKind,
    food: Option<f64>,
) -> PopulationParams {
    let key = match site.polity {
        Some(c) => format!("country:{}", c.0),
        None => format!("settlement:{}", site.id),
    };
    PopulationParams {
        mass_k: kind.mass_k,
        heat_shift_c: kind.heat_shift_c,
        heat_ends: kind.heat_ends,
        coat_clo: kind.coat_clo,
        // The profile of a species tells the least oxygen it lives in, not that of its home: only that of the
        // template is known.
        o2_home_hpa: if kind.timing.template {
            PopulationParams::default().o2_home_hpa
        } else {
            None
        },
        ..population_params(seed, &key, food, None)
    }
}

/// \[NEW\] (mother, father) of a child of a household. A partner who cannot be the other parent is not recorded: that
/// parent is unknown.
pub fn child_parents(
    kind: &PersonKind,
    head: (PersonId, Sex),
    partner: Option<(PersonId, Sex)>,
) -> (Option<PersonId>, Option<PersonId>) {
    if kind.one_sex {
        return (Some(head.0), partner.map(|p| p.0));
    }
    let of = |sex: Sex| partner.filter(|p| p.1 == sex).map(|p| p.0);
    match head.1 {
        Sex::Female => (Some(head.0), of(Sex::Male)),
        Sex::Male => (of(Sex::Female), Some(head.0)),
    }
}

/// \[NEW\] What the age of a kin depends on, ages in real years.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Family {
    pub head_age: f64,
    pub head_sex: Sex,
    /// Age of the mother of the head, when she is known.
    pub mother_age: Option<f64>,
    pub partner: Option<(f64, Sex)>,
}

/// \[NEW\] The age of a kin of a household head (`kin_age`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum KinAge {
    /// Real years.
    At(f64),
    /// Nobody alive can stand in that relation to the head.
    Impossible,
    /// The relation says nothing about the age.
    NotKin,
}

/// \[NEW\] The age of the kin with the natural key `natural`, a draw of its own, such that the household can be a family:
/// a parent is a generation older, a child was born in the fertile years of its mother.
pub fn kin_age(
    kind: &PersonKind,
    seed: WorldSeed,
    natural: &str,
    rel: Relation,
    f: &Family,
) -> KinAge {
    let h = kind.human_years(f.head_age);
    let u = stream(seed, D_LIFE)
        .sub(person_id(seed, natural))
        .unit("kin");
    let parent =
        |of: f64, mother: bool| of + crate::origin::generation_interval(seed, natural, mother);
    let up = |x: f64| (x <= KIN_MAX_Y).then_some(x);
    let x = match rel {
        Relation::Mother => up(parent(h, true)),
        Relation::Father => up(parent(h, false)),
        // One interval of each generation; the second is that of the grandparent, the first the mean of the mothers.
        Relation::Grandmother => up(parent(h + GEN_MOTHER_Y, true)),
        Relation::Grandfather => up(parent(h + GEN_MOTHER_Y, false)),
        Relation::Brother | Relation::Sister => {
            let (lo, hi) = f.mother_age.map_or((h - 10.0, h + 10.0), |m| {
                let m = kind.human_years(m);
                (
                    (h - 10.0).max(m - FERTILE_TO_Y),
                    (h + 10.0).min(m - FERTILE_FROM_Y),
                )
            });
            let lo = lo.max(0.1);
            (hi > lo).then(|| lo + (hi - lo) * u)
        }
        Relation::Cousin => Some((h + 15.0 * (2.0 * u - 1.0)).max(0.1)),
        Relation::Husband | Relation::Wife | Relation::Spouse | Relation::Partner => {
            (h >= 17.0).then(|| (h + 10.0 * (u - 0.5)).clamp(17.0, KIN_MAX_Y))
        }
        Relation::Son | Relation::Daughter => {
            let mother = match f.partner {
                Some((a, Sex::Female)) if f.head_sex != Sex::Female => a,
                _ => f.head_age, // in a species of one sex the head bears
            };
            let m = kind.human_years(mother);
            let (lo, hi) = ((m - FERTILE_TO_Y).max(0.0), (m - 17.0).min(18.0));
            (hi - lo > 0.5).then(|| (lo + (hi - lo) * u).max(0.1))
        }
        _ => return KinAge::NotKin,
    };
    x.map_or(KinAge::Impossible, |x| KinAge::At(kind.years(x)))
}

/// The causes of death the table knows. Any other is one it does not hold (`SiteState::struck`).
const CHILDHOOD_ILLNESS: &str = "childhood_illness";
const ILLNESS: &str = "illness";
const OLD_AGE: &str = "old_age";

/// \[NEW\] What takes a life at age `x` by the table `t`: `u`, one draw in 0..1, falls to one of its three hazards by their
/// shares at that age. The last one is called age only where it is the largest of the three: before, those who die of a
/// failing body die ill.
fn cause_at(t: Siler, x: f64, u: f64) -> &'static str {
    let child = t.a1 * math::exp(-t.b1 * x);
    let old = t.a3 * math::exp(t.b3 * x);
    let at = u * (child + t.a2 + old);
    if at < child {
        CHILDHOOD_ILLNESS
    } else if at < child + t.a2 || old < child || old < t.a2 {
        ILLNESS
    } else {
        OLD_AGE
    }
}

/// \[NEW\] Mortality of those who live now. Without medicine it is that of a people that holds its number
/// (`we_society::people`): it does not know the epoch. Where there is medicine it is a table \[unverified\], life
/// expectancy at birth 49.8 and 75.7 years. Deaths by the wounds and disasters the engine simulates come on top.
pub fn life_table(tech: TechTier) -> Siler {
    let (a1, b1, a2, a3, b3) = match tech {
        TechTier::Industrial => (0.180, 1.000, 0.0050, 0.80e-4, 0.091),
        TechTier::Modern => (0.007, 1.000, 0.0004, 0.20e-4, 0.103),
        _ => return people::even_table(),
    };
    Siler { a1, b1, a2, a3, b3 }
}

/// \[NEW\] Mortality of one who is followed by name: his body meets the germs itself (`illness`) and dies of them itself, so
/// the usual dead of the germs are not in the span drawn for him. Those of a germ that comes once in a life go out of the
/// part of the young, those of one that comes again out of the part of every age. The nameless die by the whole table.
fn own_table(tech: TechTier) -> Siler {
    static OWN: LazyLock<Siler> = LazyLock::new(|| {
        let t = people::even_table();
        let (born, _) = people::births_deaths(people::even_fed());
        let (once, again) = we_society::plague::usual_dead();
        // Dead for each of the born, of the `a1 / b1` whom the first years take.
        let young = (1.0 - once / born * t.b1 / t.a1).max(0.0);
        Siler {
            a1: t.a1 * young,
            a2: (t.a2 - again).max(0.0),
            ..t
        }
    });
    if tech < TechTier::Industrial {
        *OWN
    } else {
        life_table(tech)
    }
}

/// Age nobody passes in the table, human years.
const TABLE_END_Y: f64 = 150.0;

/// Growth of a people with machines, per year \[unverified\], and the age distance of mother and child used with it, years.
const GROWTH_Y: f64 = 0.001;
const GENERATION_Y: f64 = 29.0;

/// \[NEW\] Births per partnered fertile woman and human year with which a people holds its number against `life_table`. What
/// her own hunger takes from it is in her body (`vital`).
pub fn birth_rate(tech: TechTier) -> f64 {
    static MACHINES: LazyLock<[f64; 2]> = LazyLock::new(|| {
        [TechTier::Industrial, TechTier::Modern]
            .map(|t| math::exp(GROWTH_Y * GENERATION_Y) * people::births_even(life_table(t)))
    });
    match tech {
        TechTier::Industrial => MACHINES[0],
        TechTier::Modern => MACHINES[1],
        _ => people::births_wed(people::even_fed()),
    }
}

/// \[NEW\] Age at which a child takes up a trade, human years \[unverified\]: 12, and 14 where machines work.
pub fn work_age_y(tech: TechTier) -> f64 {
    if tech < TechTier::Industrial {
        12.0
    } else {
        14.0
    }
}

/// \[NEW\] The sex of a person whose relation does not say it: one draw of his own, the same wherever it is asked. Then
/// `PersonKind::body_sex`.
pub fn drawn_sex(seed: WorldSeed, pid: PersonId) -> Sex {
    if stream(seed, D_LIFE).sub(pid).unit("sex") < 0.5 {
        Sex::Female
    } else {
        Sex::Male
    }
}

/// Age range in human years by relation to the household head (w1 3.4 table).
pub fn age_range(rel: Relation) -> (f64, f64) {
    match rel {
        Relation::Mother => (45.0, 60.0),
        Relation::Father => (46.0, 66.0),
        Relation::Brother | Relation::Sister => (16.0, 40.0),
        Relation::Grandmother => (66.0, 88.0),
        Relation::Grandfather => (68.0, 90.0),
        Relation::Husband | Relation::Wife | Relation::Spouse => (24.0, 40.0),
        Relation::Partner => (23.0, 40.0),
        Relation::Son | Relation::Daughter | Relation::Grandson | Relation::Granddaughter => {
            (1.0, 6.0)
        }
        Relation::Cousin => (18.0, 40.0),
        _ => (22.0, 62.0),
    }
}

/// Age and span of a person by relation (w1 3.4 `contact_years`), real years of its kind.
pub fn contact_years(
    kind: &PersonKind,
    seed: WorldSeed,
    pid: PersonId,
    rel: Relation,
    tech: TechTier,
) -> (f64, f64) {
    let (lo, hi) = age_range(rel);
    let age = kind.years(lo + (hi - lo) * stream(seed, D_LIFE).sub(pid).unit("age"));
    (age, span_of(kind, seed, pid, tech, age))
}

/// Life span of a person alive at `age`, both in real years of its kind: the age at which the hazard since then reaches
/// -ln u, u one keyed draw of the person. A pure function of its arguments, so a lazily materialised resident
/// (w1 8.5) gets the span it would have drawn at genesis.
pub fn span_of(kind: &PersonKind, seed: WorldSeed, pid: PersonId, tech: TechTier, age: f64) -> f64 {
    let t = own_table(tech);
    let from = kind.human_years(age).clamp(0.0, TABLE_END_Y - 1.0);
    let goal = t.hazard_to(from) - math::ln(stream(seed, D_LIFE).sub(pid).unit_open("span"));
    kind.years(math::bisect(
        |x| t.hazard_to(x) - goal,
        from,
        TABLE_END_Y,
        60,
    ))
    .max(age)
}

/// \[NEW\] Why somebody dies at the end of the span drawn for him (`span_of`): one draw of his own over the hazards of
/// the table at his age. Who is not known or lives nowhere dies of an illness.
pub fn cause_of_span(st: &WorldState, or: &WorldOracles, pid: PersonId) -> String {
    let known = st
        .people
        .get(pid)
        .and_then(|p| Some((p, st.sites.get(p.core.site)?)));
    known
        .map_or(ILLNESS, |(p, s)| {
            cause_at(
                own_table(s.tech),
                human_age(or, &p.core, p.core.dies),
                stream(st.seed, D_LIFE).sub(pid).unit("cause"),
            )
        })
        .to_string()
}

/// Converts years to whole minutes (ceil), saturating.
pub fn years_to_minutes(y: f64) -> i64 {
    if !y.is_finite() {
        return 0;
    }
    (y * MINUTES_PER_YEAR as f64).ceil().clamp(-9.0e18, 9.0e18) as i64
}

/// Birth and scheduled death instants from an age and a span at `now`.
pub fn born_dies(now: Instant, age_y: f64, span_y: f64) -> (Instant, Instant) {
    let m = now.minute().0;
    let born = m.saturating_sub(years_to_minutes(age_y));
    let dies = m.saturating_add(years_to_minutes((span_y - age_y).max(0.0)));
    (Instant::at_minute(born), Instant::at_minute(dies))
}

/// Natural deaths up to `at` (w1 3.4 `settle_deaths`): persons die at their scheduled time wherever
/// they are, except on a road between settlements: the road settles its own dead. Invariant afterwards:
/// `alive == (dies > at)` for everyone else who did not die violently. The rows of a death (its estate, its witnesses)
/// follow its `PersonDied`.
pub fn settle_deaths(st: &mut WorldState, or: &WorldOracles, at: Instant) -> Vec<SimEvent> {
    settle_due(st, or, at, |_| true)
}

/// \[NEW\] (goldens:G6) `settle_deaths` for the persons of one site only: the yearly step of a long skip
/// goes site by site, and the others are not at `at` yet.
pub(crate) fn settle_deaths_at(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<SimEvent> {
    settle_due(st, or, at, |s| s == site)
}

/// The deaths due by `at` of the persons whose site `here` accepts, who died first first: an heir who dies later in the
/// same span inherits and passes on.
fn settle_due(
    st: &mut WorldState,
    or: &WorldOracles,
    at: Instant,
    here: impl Fn(SiteId) -> bool,
) -> Vec<SimEvent> {
    let due: Vec<(PersonId, String, Instant)> = st
        .people
        .living()
        .filter(|(_, p)| p.core.alive && p.core.dies <= at && here(p.core.site) && !p.on_road())
        .map(|(id, p)| (id, cause_of_span(st, or, id), p.core.dies))
        .collect();
    for (who, _, died) in &due {
        crate::daily::age_to_the_end(st, or, *who, *died);
        crate::daily::eat_to_the_end(st, *who, *died);
    }
    apply_deaths_at(st, or, &due)
        .into_iter()
        .map(|(_, e)| e)
        .collect()
}

/// \[NEW\] Deaths with an instant each, in time order (then by id). Who is dead already is skipped. All who die at one
/// instant are dead before the first estate is settled, so they do not inherit from each other. Then each has his
/// `PersonDied` with what follows from it (`estate::after_death`). A death of a wound somebody made turns his open case
/// into a killing (`law::requalify`): this is the one place every death goes through, on screen, off screen and in a
/// skip. Last, when nobody asks the bodies any more, the dead are laid down as matter (`remains::lay`) and wait for their rite
/// (`burial::due`); whom a scene holds is laid by the scene. Who dies of what the life table does not hold is counted at
/// the settlement he belongs to.
pub fn apply_deaths_at(
    st: &mut WorldState,
    or: &WorldOracles,
    rows: &[(PersonId, String, Instant)],
) -> Vec<(Instant, SimEvent)> {
    let mut rows = rows.to_vec();
    rows.sort_by(|a, b| a.2.cmp(&b.2).then(a.0.cmp(&b.0)));
    let was = st.worked;
    let mut out = Vec::new();
    for same in rows.chunk_by(|a, b| a.2 == b.2) {
        let at = same[0].2;
        st.worked = Some(at);
        for (who, _, _) in same {
            if st.people.get(*who).is_some_and(|p| p.core.alive) {
                // What he was at ends with him: what he lived of it was his, the rest of his plate is his heirs'.
                let ev = crate::action::doing::leave(st, or, *who, at);
                out.extend(ev.into_iter().map(|e| (at, e)));
                st.left_alone(*who, at);
            }
        }
        let mut dead: Vec<(PersonId, &String)> = Vec::new();
        for (who, cause, _) in same {
            if let Some(p) = st.people.get_mut(*who).filter(|p| p.core.alive) {
                p.core.alive = false;
                p.core.dies = at;
                dead.push((*who, cause));
                let of_table = [CHILDHOOD_ILLNESS, ILLNESS, OLD_AGE].contains(&cause.as_str());
                let home = p.home_site();
                // Whom a cataclysm takes is in the share of the settlement it takes already (`SiteState::kept_share`).
                let counted = of_table || crate::hazards::is_of_cataclysm(cause);
                if let Some(s) = st.sites.get_mut(home).filter(|_| !counted) {
                    s.struck += 1;
                }
            }
        }
        for (who, cause) in &dead {
            out.push((
                at,
                SimEvent::PersonDied {
                    who: *who,
                    at,
                    cause: (*cause).clone(),
                },
            ));
            out.extend(
                crate::estate::after_death(st, or, *who, at)
                    .into_iter()
                    .map(|e| (at, e)),
            );
        }
        for (who, _) in &dead {
            out.extend(crate::law::requalify(st, *who).into_iter().map(|e| (at, e)));
        }
        let mut laid = Vec::new();
        for (who, _) in &dead {
            crate::remains::lay_down(st, *who, at, &mut laid);
            crate::burial::due(st, *who, at);
            st.people.bury(*who);
        }
        out.extend(laid.into_iter().map(|e| (at, e)));
    }
    st.worked = was;
    out
}

/// Violent or bodily deaths (w1 3.4 `apply_deaths`), all at `at`: duplicates and already dead are skipped
/// (`apply_deaths_at`).
pub fn apply_deaths(
    st: &mut WorldState,
    or: &WorldOracles,
    rows: &[(PersonId, String)],
    at: Instant,
) -> Vec<SimEvent> {
    let rows: Vec<(PersonId, String, Instant)> = rows
        .iter()
        .map(|(who, cause)| (*who, cause.clone(), at))
        .collect();
    apply_deaths_at(st, or, &rows)
        .into_iter()
        .map(|(_, e)| e)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: WorldSeed = WorldSeed(7);

    /// A small species that is grown up at 3 and lives 15 years.
    fn small() -> PersonKind {
        PersonKind::of(&SpeciesProfile {
            species_id: SpeciesId(77),
            is_human: false,
            mass_kg: 5.0,
            lifespan_y: 15.0,
            maturity_y: 3.0,
            ..human_profile()
        })
    }

    /// A slow species that is grown up at 100 and lives 500 years.
    fn slow() -> PersonKind {
        PersonKind::of(&SpeciesProfile {
            species_id: SpeciesId(78),
            is_human: false,
            lifespan_y: 500.0,
            maturity_y: 100.0,
            ..human_profile()
        })
    }

    /// H(15) = 0.3014/1.05 (1 - e^-15.75) + 0.01458 x 15 + 0.00013/0.088 (e^1.32 - 1) = 0.28703 + 0.21866 + 0.00405.
    #[test]
    fn the_table_by_hand() {
        let t = life_table(TechTier::Medieval);
        assert_eq!(t, life_table(TechTier::Neolithic));
        assert!(
            (t.hazard_to(15.0) - 0.50974).abs() < 0.001,
            "{}",
            t.hazard_to(15.0)
        );
        assert!((t.survival(15.0) - 0.601).abs() < 0.001);
        // The half of the born is dead at 26.88, the half of those alive at 25 at 57.50.
        assert!((t.hazard_to(26.88) - math::ln(2.0)).abs() < 0.002);
        assert!((t.hazard_to(57.50) - t.hazard_to(25.0) - math::ln(2.0)).abs() < 0.002);
        let rates = [0.2544, 0.2544, 0.2544, 0.2544, 0.2544, 0.1693, 0.1203];
        for (tech, want) in TechTier::ALL.iter().zip(rates) {
            assert!(
                (birth_rate(*tech) - want).abs() < 0.0005,
                "{tech}: {}",
                birth_rate(*tech)
            );
        }
    }

    #[test]
    fn children_die() {
        let kind = PersonKind::human();
        let own = own_table(TechTier::Medieval);
        assert_eq!(own, own_table(TechTier::Neolithic));
        // The germs take their part of the followed through the body, not by the span.
        let (at5, at15) = (own.survival(5.0), own.survival(15.0));
        assert!(at5 > 0.698 && at15 > 0.601 && at15 < 0.8, "{at5} {at15}");
        for (tech, at5, at15) in [
            (TechTier::Neolithic, at5, at15),
            (TechTier::Medieval, at5, at15),
            (TechTier::Modern, 0.991, 0.986),
        ] {
            let spans: Vec<f64> = (0..20_000)
                .map(|i| span_of(&kind, SEED, PersonId(i), tech, 0.0))
                .collect();
            let alive = |y: f64| spans.iter().filter(|s| **s > y).count() as f64 / 20_000.0;
            assert!((alive(5.0) - at5).abs() < 0.015, "{tech}: {}", alive(5.0));
            assert!(
                (alive(15.0) - at15).abs() < 0.015,
                "{tech}: {}",
                alive(15.0)
            );
        }
    }

    #[test]
    fn a_span_is_conditional_on_the_age() {
        let kind = PersonKind::human();
        let t = own_table(TechTier::Medieval);
        let spans: Vec<f64> = (0..20_000)
            .map(|i| span_of(&kind, SEED, PersonId(i), TechTier::Medieval, 60.0))
            .collect();
        assert!(spans.iter().all(|s| *s > 60.0));
        let share = spans.iter().filter(|s| **s > 80.0).count() as f64 / 20_000.0;
        assert!(
            (share - math::exp(t.hazard_to(60.0) - t.hazard_to(80.0))).abs() < 0.015,
            "{share}"
        );
        // The same person of another species dies at the same maturity.
        let s = small();
        for i in 0..50 {
            let there = span_of(&s, SEED, PersonId(i), TechTier::Medieval, s.years(60.0));
            assert!(
                (there - s.years(spans[i as usize])).abs() < 1e-6,
                "{i}: {there}"
            );
        }
        // The oldest who may be made has a span too.
        assert!(
            span_of(
                &kind,
                SEED,
                PersonId(1),
                TechTier::Medieval,
                MAX_HUMAN_AGE_Y
            ) >= MAX_HUMAN_AGE_Y
        );
    }

    #[test]
    fn the_human_kind_changes_nothing() {
        let human = PersonKind::human();
        assert_eq!(human.pace(), 1.0);
        for x in 0..=120 {
            let x = f64::from(x);
            assert_eq!((human.years(x), human.human_years(x)), (x, x));
            for kind in [small(), slow()] {
                assert!((kind.human_years(kind.years(x)) - x).abs() < 1e-9, "{x}");
            }
        }
        let near = |a: f64, b: f64, by: f64| assert!((a - b).abs() < by, "{a} is not {b}");
        let s = small();
        for (y, want) in [
            (16.0, 2.6),
            (17.0, 2.8),
            (18.0, 3.0),
            (45.0, 9.568),
            (85.0, 18.0),
            (120.0, 25.0),
        ] {
            near(s.years(y), want, 1e-3);
        }
        let l = slow();
        for (y, want) in [(16.0, 86.67), (45.0, 318.92), (120.0, 833.33)] {
            near(l.years(y), want, 1e-2);
        }
        near(l.human_years(200.0), 30.33, 1e-2);
        assert!((s.mass_k - 5.0 / 70.0).abs() < 1e-12);
        // "old" (0.8 life = 8) lies before maturity 9: it is then the middle, 9.5, and the scale still rises.
        let late = PersonKind::of(&SpeciesProfile {
            species_id: SpeciesId(79),
            is_human: false,
            lifespan_y: 10.0,
            maturity_y: 9.0,
            ..human_profile()
        });
        assert!((1..=120).all(|y| late.years(f64::from(y)) > late.years(f64::from(y - 1))));
        near(late.years(Timing::of(&HUMAN).old_y), 9.5, 1e-9);
    }

    /// A family of a head of 40 can be one, in every kind.
    #[test]
    fn the_ages_of_a_family_fit_together() {
        for kind in [PersonKind::human(), small(), slow()] {
            let head = kind.years(40.0);
            for i in 0..200 {
                let key = format!("kin{i}");
                let f = Family {
                    head_age: head,
                    head_sex: Sex::Male,
                    mother_age: Some(kind.years(62.0)),
                    partner: Some((kind.years(36.0), Sex::Female)),
                };
                let at = |rel| match kin_age(&kind, SEED, &key, rel, &f) {
                    KinAge::At(y) => Some(kind.human_years(y)),
                    _ => None,
                };
                let mother = at(Relation::Mother);
                assert!(
                    mother.is_none_or(|m| m > 40.0 && m <= KIN_MAX_Y + 1e-6),
                    "{mother:?}"
                );
                let son = at(Relation::Son).expect("a child of a mother of 36");
                assert!(
                    son > 0.0 && (FERTILE_FROM_Y..=FERTILE_TO_Y).contains(&(36.0 - son)),
                    "{son}"
                );
                let brother = at(Relation::Brother).expect("a brother");
                assert!((30.0 - 1e-6..=46.0 + 1e-6).contains(&brother), "{brother}");
                assert_eq!(
                    kin_age(&kind, SEED, &key, Relation::Neighbor, &f),
                    KinAge::NotKin
                );
            }
        }
        // A head of 16 has no child.
        let young = Family {
            head_age: 16.0,
            head_sex: Sex::Female,
            mother_age: None,
            partner: None,
        };
        assert_eq!(
            kin_age(&PersonKind::human(), SEED, "x", Relation::Son, &young),
            KinAge::Impossible
        );
    }

    #[test]
    fn parents_are_recorded_by_sex() {
        let (a, b) = (PersonId(1), PersonId(2));
        let human = PersonKind::human();
        assert_eq!(
            child_parents(&human, (a, Sex::Male), Some((b, Sex::Female))),
            (Some(b), Some(a))
        );
        assert_eq!(
            child_parents(&human, (a, Sex::Female), Some((b, Sex::Male))),
            (Some(a), Some(b))
        );
        assert_eq!(
            child_parents(&human, (a, Sex::Female), Some((b, Sex::Female))),
            (Some(a), None)
        );
        assert_eq!(child_parents(&human, (a, Sex::Male), None), (None, Some(a)));
        let one = PersonKind {
            one_sex: true,
            ..human
        };
        assert_eq!(
            child_parents(&one, (a, Sex::Female), Some((b, Sex::Female))),
            (Some(a), Some(b))
        );
        assert_eq!(one.relation(Relation::Father), Relation::Mother);
        assert!(
            one.can_beget(Sex::Female, Sex::Female) && !human.can_beget(Sex::Female, Sex::Female)
        );
    }

    /// The site step settles exactly what the world step settles there, and nothing elsewhere.
    #[test]
    fn settle_deaths_at_leaves_other_sites_alone() {
        use crate::tests::{oracles, site_a, site_b, world};
        let or = oracles(false);
        let (mut st, ids) = world(44, &or);
        // ids 0..5 live at site a, 5..8 at site b
        let (here, later, there) = (ids[2], ids[0], ids[5]);
        let at = st.now.saturating_add(we_core::time::Span::minutes(1000));
        let died = st.now.saturating_add(we_core::time::Span::minutes(400));
        for pid in &ids {
            st.people.get_mut(*pid).expect("p").core.dies =
                at.saturating_add(we_core::time::Span::minutes(1));
        }
        for pid in [here, there] {
            st.people.get_mut(pid).expect("p").core.dies = died;
        }
        // What took them is drawn from the table of their ages.
        let causes = [here, there].map(|p| (p, cause_of_span(&st, &or, p)));
        assert!((causes.iter())
            .all(|(_, c)| [CHILDHOOD_ILLNESS, ILLNESS, OLD_AGE].contains(&c.as_str())));
        let row = |who: PersonId| SimEvent::PersonDied {
            who,
            at: died,
            cause: (causes.iter())
                .find(|c| c.0 == who)
                .map(|c| c.1.clone())
                .expect("one of the two"),
        };
        let deaths = |rows: Vec<SimEvent>| {
            rows.into_iter()
                .filter(|e| matches!(e, SimEvent::PersonDied { .. }))
                .collect::<Vec<_>>()
        };
        let alive = |st: &WorldState, pid: PersonId| st.people.get(pid).expect("p").core.alive;

        assert_eq!(
            deaths(settle_deaths_at(&mut st, &or, site_a(), at)),
            [row(here)]
        );
        assert!(!alive(&st, here) && alive(&st, later) && alive(&st, there));
        assert!(
            settle_deaths_at(&mut st, &or, site_a(), at).is_empty(),
            "nobody dies twice"
        );
        assert_eq!(
            deaths(settle_deaths_at(&mut st, &or, site_b(), at)),
            [row(there)]
        );
        assert!(
            settle_deaths(&mut st, &or, at).is_empty(),
            "both sites are settled"
        );
    }

    /// Rows given out of order are settled in time order; a second row of a dead man is no second death.
    #[test]
    fn deaths_come_at_their_own_instants() {
        use crate::tests::{oracles, world};
        let or = oracles(false);
        let (mut st, ids) = world(45, &or);
        let t = |m: i64| st.now.saturating_add(we_core::time::Span::minutes(m));
        let (first, second) = (t(10), t(20));
        let rows = [
            (ids[3], "fire".to_string(), second),
            (ids[4], "fall".to_string(), first),
            (ids[4], "fire".to_string(), second),
        ];
        let out = apply_deaths_at(&mut st, &or, &rows);
        let died: Vec<(PersonId, Instant, String)> = out
            .iter()
            .filter_map(|(t, e)| match e {
                SimEvent::PersonDied { who, at, cause } => {
                    assert_eq!(t, at);
                    Some((*who, *at, cause.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            died,
            [
                (ids[4], first, "fall".to_string()),
                (ids[3], second, "fire".to_string())
            ]
        );
        assert!(
            out.windows(2).all(|w| w[0].0 <= w[1].0),
            "the rows are in time order"
        );
        assert_eq!(st.people.get(ids[4]).expect("p").core.dies, first);
    }

    #[test]
    fn same_seed_same_years() {
        let kind = PersonKind::human();
        let years = |seed: u64| {
            contact_years(
                &kind,
                WorldSeed(seed),
                PersonId(5),
                Relation::Son,
                TechTier::Medieval,
            )
        };
        assert_eq!(years(1), years(1));
        assert_ne!(years(1), years(2));
    }
}
