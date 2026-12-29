//! \[NEW\] What a person takes in of what is at his place outside a scene: the one answer for what he is shown, whom he can
//! talk to and who can tell of a deed. By eye, ear, touch and nose, and by the senses beyond the human ones. A scene
//! knows where in the place everybody stands and has its own pass, by the same rules (`beyond_human`, `person_senses`).
use crate::oracles::WorldOracles;
use crate::state::{Person, WorldState};
use std::cell::OnceCell;
use we_body::body::StepCtx;
use we_body::params::BodyParams;
use we_contracts::perception::{Senses, SensesBodyView, SensesPartFunctions};
use we_contracts::scales::{
    HearLevel, Medium, PerceptLevel, PlaceKind, Sense, SightLevel, SmellLevel, VibrationLevel,
};
use we_contracts::world::SpeciesProfile;
use we_core::id::{ActorId, PersonId, PlaceId, SiteId};
use we_core::time::Instant;
use we_perception::senses::observer::{senses_of, SenseTraits};
use we_perception::senses::sound::{self, SoundEvent};
use we_perception::senses::{channels, light};

/// Height of somebody without a body, m.
pub const DEFAULT_HEIGHT_M: f64 = 1.7;
/// Side of a field or a forest whose area nobody states, m, and of any other such place (we-space `arena`).
const OPEN_SIDE_M: f64 = 410.0;
const ROOM_SIDE_M: f64 = 10.0;

/// Mean distance of two people somewhere on a square of this area, m (0.5214 of its side). Outside a scene nobody has a
/// position inside his place.
pub fn mean_distance_m(area_m2: f64) -> f64 {
    0.5214 * area_m2.max(0.0).sqrt()
}

/// How far apart two people of a place are, m. A place without an area has the side a scene gives it.
pub fn apart_m(place: &we_contracts::space::Place) -> f64 {
    let side = match place.kind {
        PlaceKind::Forest | PlaceKind::Field => OPEN_SIDE_M,
        _ => ROOM_SIDE_M,
    };
    mean_distance_m(place.area_m2.unwrap_or(side * side))
}

/// The functions of eyes, ears and head left by the wounds (w3 3.6.3 `part_functions`); wounds
/// that do not fit the schema are skipped.
pub fn sense_functions(wounds: &[we_body::types::Wound]) -> SensesPartFunctions {
    let fit: Vec<we_body::types::Wound> =
        wounds.iter().filter(|w| w.fits_schema()).cloned().collect();
    let f = we_body::injury::part_functions(&fit);
    SensesPartFunctions {
        eyes: Some(f.eyes),
        ears: Some(f.ears),
        head: Some(f.head),
        ..Default::default()
    }
}

/// The senses of a person (s08 3.9 senses_of): his species, his own acuity and hearing, age, blood
/// alcohol, pain, fatigue, sleep, blood-loss shock, the head under water and the wounded eyes and ears
/// (s06 3.12) of the body. `waking`: as he has them when awake, whatever he does now (a scene keeps the
/// sleep of its actors apart). None without a body or when the senses refuse the view.
pub fn person_senses(
    st: &WorldState,
    or: &WorldOracles,
    pid: PersonId,
    at: Instant,
    waking: bool,
) -> Option<Senses> {
    // A species the biosphere does not list was told as a gap where the person was made: the human card.
    let native = crate::action::native_profile(st, or, pid).ok().flatten();
    let ctx = st.step_ctx(pid, at);
    senses_of_body(st.people.get(pid)?, native, at, &ctx, &or.body, waking).ok()
}

/// `person_senses` of somebody who is at hand without the world (a scene that takes over a body).
pub fn senses_of_body(
    who: &Person,
    native: Option<&SpeciesProfile>,
    at: Instant,
    ctx: &StepCtx,
    p: &BodyParams,
    waking: bool,
) -> Result<Senses, String> {
    let b = who.body.as_ref().ok_or_else(|| "no body".to_string())?;
    let nv = b.needs_view(ctx, p);
    let view = SensesBodyView {
        bac_g_l: Some(b.intox.bac_g_l).filter(|x| x.is_finite()),
        pain: Some(b.pain)
            .filter(|x| x.is_finite())
            .map(we_body::pain::pain01),
        arousal: Some(0.0),
        asleep: Some(b.asleep() && !waking),
        age_years: Some(who.core.age_years(at)).filter(|x| x.is_finite()),
        fatigue: Some(f64::from(nv.exhausted.min(3)) / 3.0),
        // A wound has a part, not a side of the head: no eye is reported on its own.
        part_functions: Some(sense_functions(&b.wounds)),
        submerged: Some(b.water.in_water && b.water.head == we_body::types::HeadPos::Under),
        // w3 3.6.3: the shock of the blood-loss share alone (class 2 begins at the 0.15 of
        // the kernel's vital_status), not the cold shock.
        shock: Some(we_body::bleeding::shock_class_of(b.blood.lost_l, b.blood_volume_l()) >= 2),
        ..Default::default()
    };
    let own = b.profile.own_senses().map_err(|e| e.to_string())?;
    let kind = native.map_or_else(SenseTraits::default, SenseTraits::of_species);
    let traits = SenseTraits {
        acuity: own.acuity,
        hearing_loss_db: own.hearing_loss_db,
        ..kind
    };
    senses_of(&view, &traits, None).map_err(|e| e.to_string())
}

fn life_medium(m: Medium) -> we_cosmos::life::tables::Medium {
    match m {
        Medium::Water => we_cosmos::life::tables::Medium::Water,
        Medium::Air | Medium::Ground => we_cosmos::life::tables::Medium::Air,
    }
}

/// Reach of a sense between two heads, m, by the media they are in (s03 3.35): `base_m` is its reach in its own medium.
pub fn reach_between(sense: Sense, base_m: f64, me_in: Medium, other_in: Medium) -> f64 {
    we_cosmos::life::perception::reach(
        sense,
        base_m,
        life_medium(me_in),
        true,
        Some(life_medium(other_in)),
    )
}

/// A body near an observer, as the senses beyond the human ones meet it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct NearBody {
    pub dist_m: f64,
    /// What the head of the observer is in, and what the body is in.
    pub me_in: Medium,
    pub it_in: Medium,
    pub sight_blocked: bool,
    pub smell_blocked: bool,
    /// It lives: a dead body or a thing shakes no ground and has no field.
    pub lives: bool,
    /// It is warmer than what is round it.
    pub warm: bool,
}

/// What the senses beyond the human ones tell an awake observer of a native species of a body near him: the one
/// rule of the scenes and of the daily mode. A nose counts only where it is keener than the human one (what a
/// human smells of a person is not modelled).
pub fn beyond_human(me: &SpeciesProfile, near: &NearBody) -> Vec<PerceptLevel> {
    let reach = |x: Sense| reach_between(x, me.reach_m(x), near.me_in, near.it_in);
    let within = |x: Sense| {
        let r = reach(x);
        r > 0.0 && near.dist_m <= r
    };
    let mut out = Vec::new();
    if (near.lives && within(Sense::Vibration))
        || (!near.sight_blocked
            && (within(Sense::Echolocation)
                || (near.lives && within(Sense::Electroreception))
                || (near.warm && within(Sense::Heat))))
    {
        out.push(PerceptLevel::Vibration(VibrationLevel::Felt));
    }
    let r = reach(Sense::Smell);
    if me.reach_m(Sense::Smell) > Sense::Smell.human_reach_m()
        && !near.smell_blocked
        && near.dist_m <= r
    {
        out.push(PerceptLevel::Smell(
            if near.dist_m <= r * channels::CLEAR_SHARE {
                SmellLevel::Clear
            } else {
                SmellLevel::Faint
            },
        ));
    }
    out
}

/// Somebody awake at a place, and what he takes in the people and things there with.
#[derive(Clone, Debug)]
pub struct View<'a> {
    pub who: PersonId,
    pub senses: Senses,
    /// None = the human card.
    pub native: Option<&'a SpeciesProfile>,
    pub site: SiteId,
    pub here: PlaceId,
    /// How far he is from anybody and anything there, m.
    pub dist_m: f64,
    /// Mean free path of sight between stems, m.
    pub stems_m: Option<f64>,
    pub medium: Medium,
    pub at: Instant,
    lux: OnceCell<Option<f64>>,
}

impl View<'_> {
    /// The light he sees by (`sky::light_in`), worked out once.
    pub fn light(&self, st: &WorldState, or: &WorldOracles) -> Option<f64> {
        *self
            .lux
            .get_or_init(|| crate::sky::light_in(st, or, self.site, Some(self.here), self.at))
    }

    /// Whether he finds a thing that lies `dist_m` away without his eyes: by its echo.
    pub fn finds(&self, dist_m: f64) -> bool {
        let near = NearBody {
            dist_m,
            me_in: self.medium,
            it_in: self.medium,
            sight_blocked: false,
            smell_blocked: false,
            lives: false,
            warm: false,
        };
        self.native.is_some_and(|n| {
            beyond_human(n, &near)
                .iter()
                .any(|l| matches!(l, PerceptLevel::Vibration(VibrationLevel::Felt)))
        })
    }
}

/// The view of `pid` at `here`; None = he is not awake, or `here` is no place of his settlement.
pub fn view_of<'a>(
    st: &WorldState,
    or: &'a WorldOracles,
    pid: PersonId,
    here: PlaceId,
    at: Instant,
) -> Option<View<'a>> {
    let p = st.people.get(pid).filter(|p| p.core.alive)?;
    if !crate::contacts::awake_at(st, pid, at) {
        return None;
    }
    let site = p.core.site;
    // A world without places: one room.
    let place = match or.place_graph(site) {
        Some(g) => Some(g.place(here).ok()?),
        None => None,
    };
    Some(View {
        who: pid,
        senses: person_senses(st, or, pid, at, true)?,
        native: crate::action::native_profile(st, or, pid).ok().flatten(),
        site,
        here,
        dist_m: place.map_or_else(|| mean_distance_m(ROOM_SIDE_M * ROOM_SIDE_M), apart_m),
        stems_m: place.and_then(|p| p.sight_path_m),
        medium: place.map_or(Medium::Air, |p| p.medium.perception()),
        at,
        lux: OnceCell::new(),
    })
}

/// How a body at his place is noticed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Noticed {
    pub seen: SightLevel,
    pub heard: HearLevel,
    /// Skin on skin.
    pub touched: bool,
    /// Felt through the ground, by echo, by its field or its warmth.
    pub felt: bool,
    pub smelt: SmellLevel,
}

impl Noticed {
    pub fn any(self) -> bool {
        self.seen > SightLevel::None
            || self.heard > HearLevel::None
            || self.touched
            || self.felt
            || self.smelt > SmellLevel::None
    }
    /// He can say who it is, if he knows him: a face, or a hand on him.
    pub fn made_out(self) -> bool {
        self.seen >= SightLevel::Face || self.touched
    }
}

/// A body as others notice it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SeenBody {
    pub height_m: f64,
    pub moves: bool,
    /// It lives, and is warmer than what is round it.
    pub warm: bool,
    /// The sound it makes by being there, dB at 1 m.
    pub steps_db: Option<f64>,
}

/// How he takes in a body at his place, by its size, movement, warmth and sound: the one rule for people and beasts.
/// `lux`: the light there (`sky::light_in`); unknown light is dark.
pub fn notice_body(
    _st: &WorldState,
    _or: &WorldOracles,
    v: &View,
    lux: Option<f64>,
    b: &SeenBody,
) -> Noticed {
    let s = &v.senses;
    let seen = lux.map_or(SightLevel::None, |lux| {
        light::sight_level(
            v.dist_m,
            b.height_m,
            lux * s.lux_factor,
            1.0,
            s.sight,
            b.moves,
            true,
        )
    });
    let mut out = Noticed {
        seen: light::forest_level(seen, v.dist_m, v.stems_m, b.moves),
        heard: b.steps_db.map_or(HearLevel::None, |db| hears(v, db, false)),
        touched: v.dist_m <= channels::TOUCH_M && s.touch > 0.0,
        felt: false,
        smelt: SmellLevel::None,
    };
    if let Some(native) = v.native {
        let near = NearBody {
            dist_m: v.dist_m,
            me_in: v.medium,
            it_in: v.medium,
            sight_blocked: false,
            smell_blocked: false,
            lives: b.warm,
            warm: b.warm,
        };
        for level in beyond_human(native, &near) {
            match level {
                PerceptLevel::Vibration(x) => out.felt |= x != VibrationLevel::None,
                PerceptLevel::Smell(x) => out.smelt = x,
                _ => {}
            }
        }
    }
    out
}

/// What he hears of a sound of so many dB at 1 m made at his place, over the quiet of it. No hearing loss figure = deaf.
pub fn hears(v: &View, db_1m: f64, speech: bool) -> HearLevel {
    let Some(loss) = v.senses.hearing_loss_db else {
        return HearLevel::None;
    };
    let db = sound::level_at(db_1m, v.dist_m, 0.0, sound::AIR_ABSORPTION_DB_M);
    sound::hear_level(db, sound::AMBIENT_DEFAULT_DB, loss, speech)
}

/// A person as others notice him. `dead`: a body that lies there; it does not move, makes no sound and is as cold as the
/// place. Who is awake is heard by his steps, a sleeper and a senseless one by the breath.
fn body_of(st: &WorldState, other: PersonId, dead: bool, at: Instant) -> SeenBody {
    let up = !dead && crate::contacts::awake_at(st, other, at);
    SeenBody {
        height_m: st
            .people
            .get(other)
            .and_then(|p| p.body.as_ref())
            .map_or(DEFAULT_HEIGHT_M, |b| b.profile.cm / 100.0),
        moves: up,
        warm: !dead,
        steps_db: (!dead).then(|| {
            if up {
                SoundEvent::Footsteps.db_1m()
            } else {
                SoundEvent::Breathing.db_1m()
            }
        }),
    }
}

/// Is there skin on skin between them: one holds the other, or [unverified] the other sleeps in the home of both, where
/// the people of a household lie within reach of each other.
fn touches(st: &WorldState, v: &View, other: PersonId) -> bool {
    if !(v.senses.touch > 0.0) {
        return false;
    }
    let (me, it) = (ActorId::Person(v.who), ActorId::Person(other));
    if st.marks.held_by(me).contains(&it) || st.marks.held_by(it).contains(&me) {
        return true;
    }
    let home = |p: PersonId| st.people.get(p).and_then(|p| p.ext.home);
    home(v.who) == Some(v.here)
        && home(other) == Some(v.here)
        && st
            .people
            .get(other)
            .is_some_and(|p| p.core.alive && crate::contacts::abed(p, v.at))
}

/// How he takes in another at his place, by every channel. `lux` as `sky::light_in` has it; `dead`: a body that lies
/// there. Whether that one hides from him (`WorldState::hidden_from`) is asked by the caller.
pub fn notice(
    st: &WorldState,
    or: &WorldOracles,
    v: &View,
    lux: Option<f64>,
    other: PersonId,
    dead: bool,
) -> Noticed {
    let mut out = notice_body(st, or, v, lux, &body_of(st, other, dead, v.at));
    out.touched |= touches(st, v, other);
    out
}

/// Does he take that one, who lives, in at all? The cheap senses are asked first: the light is worked out only when they
/// tell nothing.
pub fn perceives(st: &WorldState, or: &WorldOracles, v: &View, other: PersonId) -> bool {
    if notice(st, or, v, None, other, false).any() {
        return true;
    }
    notice(st, or, v, v.light(st, or), other, false).any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{oracles, site_a, world};

    /// By the light and the size of the place: a figure in a dark street, a face by day, only a figure across a field, and
    /// nobody in the dark. Steps are heard in any light, and in the dark who is near is still noticed.
    #[test]
    fn a_body_is_noticed_by_light_distance_and_sound() {
        let or = oracles(false);
        let (st, ids) = world(71, &or);
        let view = |dist_m: f64| View {
            who: ids[0],
            senses: Senses {
                hearing_loss_db: Some(0.0),
                ..Senses::default()
            },
            native: None,
            site: site_a(),
            here: PlaceId(1),
            dist_m,
            stems_m: None,
            medium: Medium::Air,
            at: st.now,
            lux: OnceCell::new(),
        };
        let body = |steps_db: Option<f64>| SeenBody {
            height_m: 1.7,
            moves: true,
            warm: true,
            steps_db,
        };
        let seen =
            |lux: Option<f64>, d: f64| notice_body(&st, &or, &view(d), lux, &body(None)).seen;
        assert_eq!(seen(Some(0.001), 15.64), SightLevel::Figure);
        assert_eq!(seen(Some(10_000.0), 15.64), SightLevel::Face);
        assert_eq!(seen(Some(10_000.0), 52.14), SightLevel::Figure);
        assert_eq!(seen(Some(0.0), 15.64), SightLevel::None);
        assert_eq!(seen(None, 15.64), SightLevel::None);
        let steps = Some(SoundEvent::Footsteps.db_1m());
        let dark = notice_body(&st, &or, &view(2.0), Some(0.0), &body(steps));
        assert!(dark.any() && dark.seen == SightLevel::None && dark.heard > HearLevel::None);
    }
}
