//! Events returned by every mutator of we-sim (w1 4.2). The record is the audit trail.
use serde::{Deserialize, Serialize};
use we_contracts::actions::{Cost, TargetRef};
use we_contracts::effect::Effect;
use we_contracts::keys::{PolityId, VerbKey};
use we_contracts::scales::TravelMode;
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::scale::Degree;
use we_core::sched::Lod;
use we_core::time::{Instant, LocalDay};

/// Typed events of the world layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SimEvent {
    /// One judged and executed action (w1 3.7.1 step 10). Refusals are never logged. `check` is the
    /// record of its roll, the same value as `Outcome::check` (skill, degree, and for a contest
    /// versus_degree and won); None for a verb without a check. `target` is the request's target.
    /// `versus` is the opponent of a contest, whatever its outcome; None for any other verb.
    Action {
        n: u64,
        actor: ActorId,
        verb: VerbKey,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<TargetRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        versus: Option<ActorId>,
        key: String,
        done: bool,
        code: Option<String>,
        cost: Cost,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<we_contracts::simple::SimpleMap>,
        degree: Option<Degree>,
        start: Instant,
        end: Instant,
        forced: bool,
    },
    /// A person died (w1 3.4).
    PersonDied {
        who: PersonId,
        at: Instant,
        cause: String,
    },
    /// A person fell ill (w1 3.15 d): from people in the same place, as a first case, or from foul water or food.
    /// `illness` is its name ("common_cold").
    FellIll { who: PersonId, illness: String },
    /// \[NEW\] A notable change in a body during a daily step. `at` is the instant it happened.
    Body {
        who: ActorId,
        at: Instant,
        kind: String,
        detail: Option<String>,
        cause: Option<String>,
    },
    /// A person was materialised from its natural key (w1 3.16).
    Materialised {
        who: PersonId,
        natural: String,
        site: SiteId,
    },
    /// A walker arrived (w1 3.21.3).
    Arrived {
        who: ActorId,
        place: PlaceId,
        at: Instant,
    },
    /// Mind-owned change (mood, tie, transfer, wage).
    Mind(we_mind::events::MindEvent),
    /// A law case step (w1 3.24).
    Law { case: u32, step: String },
    /// \[NEW\] A captivity by a private captor ended outside a scene; `by` is `Captive.ended_by`
    /// ("escape", "release:captor_dead").
    CaptivityEnded { who: PersonId, by: String },
    /// Attendance of a work day was judged (w1 3.25). `sick` \[NEW\]: his body could not work that day; the absence
    /// then costs no strike.
    Attendance {
        who: PersonId,
        day: LocalDay,
        arrived: Option<u32>,
        strikes: u16,
        fired: bool,
        sick: bool,
    },
    /// An obligation was broken (w1 3.29).
    ObligationBroken { debtor: String, creditor: String },
    /// A new war was seen by a site (w1 3.22.2).
    WarDeclared { site: SiteId, enemy: PolityId },
    /// A war ended and squads were dissolved (w1 8.10) \[NEW\].
    WarEnded { site: SiteId, enemy: PolityId },
    /// \[NEW\] The country of a site has another ruler. `new_house`: also another ruling house.
    RulerChanged {
        site: SiteId,
        polity: PolityId,
        figure: u32,
        name: Option<String>,
        house_name: Option<String>,
        new_house: bool,
    },
    /// A muster notice.
    Mustered {
        site: SiteId,
        enemy: PolityId,
        size: u32,
    },
    /// A person was drafted.
    Drafted { who: PersonId, enemy: PolityId },
    /// A drafted person joined a squad.
    Enlisted {
        who: PersonId,
        unit: String,
        rank: crate::polity::Rank,
    },
    /// A dwelling became uninhabitable.
    Displaced { who: PersonId, cause: String },
    /// \[NEW\] The people of a site were told of a hazard (`wide::tell`): one row for each piece of news. Who saw it, who
    /// heard of it and who does not know it is in their minds, under this fact.
    HazardTold {
        site: SiteId,
        fact: we_contracts::keys::FactId,
    },
    /// \[NEW\] Somebody got out of a burning building alive.
    OutOfFire {
        who: PersonId,
        from: PlaceId,
        to: PlaceId,
        at: Instant,
    },
    /// A hazard hit a home (w1 3.28).
    HomeDamaged {
        site: SiteId,
        address: String,
        level: u8,
        cause: String,
    },
    /// Items lying in a damaged home (w1 3.28 gear).
    ItemsLost {
        who: PersonId,
        goods: Vec<String>,
        cause: String,
    },
    /// \[NEW\] Things lying in a place a hazard hit were destroyed or broken. `place` is "{PlaceId:?}".
    ThingsLost {
        site: SiteId,
        place: String,
        goods: Vec<String>,
        cause: String,
    },
    /// \[NEW\] Things that lay in a fire. What is left of them is in their lumps. `place` is "{PlaceId:?}".
    ThingsBurnt {
        site: SiteId,
        place: String,
        goods: Vec<String>,
        cause: String,
    },
    /// \[NEW\] A shift brought forth so many pieces of a ware; of food it says 1.
    Made {
        who: PersonId,
        spec: String,
        count: u32,
    },
    /// \[NEW\] A flood wetted `n` things that were dry. `place` is "{PlaceId:?}".
    ThingsWet { site: SiteId, place: String, n: u32 },
    /// Knowledge upkeep forgot facts.
    Forgot { count: u32 },
    /// Tier change of a person (ARCHITECTURE.md 7.3).
    LodChanged { who: PersonId, lod: Lod },
    /// Days of a site that were folded instead of simulated (ARCHITECTURE.md 7.2 long skips).
    Rollup {
        site: SiteId,
        from: LocalDay,
        to: LocalDay,
    },
    /// Statistical outcome of a rollup \[NEW\]: population before and after, and the net cash moved
    /// to (positive) or from the residents' wallets.
    RolledUp {
        site: SiteId,
        days: u32,
        population: (u64, u64),
        net_cash: i64,
    },
    /// An effect of a store outside we-mind was applied by the router (items, posture, aid, place states, traces, transit).
    Applied { owner: String, effect: Box<Effect> },
    /// An effect this crate did not apply: its owning store lives above this crate's reach, or the store here
    /// did not take it (no body, no such wound, a tourniquet off a limb). Passed on unchanged.
    Routed { owner: String, effect: Box<Effect> },
    /// An offence was recorded as a raw case.
    Offence { case: u32, actor: PersonId },
    /// Missing data, reported once.
    Gap { code: String },
    /// A daily background summary of a person simulated off screen.
    Background {
        who: PersonId,
        day: LocalDay,
        worked: bool,
        meals: u32,
    },
    /// A local hazard outcome at a site (s10 2.6): event, damaged or burning place, price shock.
    Hazard {
        site: SiteId,
        kind: String,
        detail: String,
    },
    /// A creature body died in the daily tick.
    CreatureDied {
        id: we_core::id::CreatureId,
        cause: String,
    },
    /// \[NEW\] A dead body was laid down as matter (`remains`). `who`: a person, else `species` is the animal. `item` is
    /// the thing it is now; None = it lies at no known place, or nothing was left of it.
    Remains {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        who: Option<PersonId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        species: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<ItemId>,
        at: Instant,
    },
    /// \[NEW\] People did to a dead person what their custom asks. `item` is the body, `hands` who did it, from `begin`
    /// to `at`; `place` is "{PlaceId:?}".
    Buried {
        who: PersonId,
        item: ItemId,
        site: SiteId,
        way: crate::state::Way,
        place: String,
        hands: Vec<PersonId>,
        begin: Instant,
        at: Instant,
    },
    /// \[NEW\] `who` left off at `at` what he was at since `start`; what it did to him and to others follows. `whole`: he had
    /// done all of it. Not `done`: in the end nothing came of it, the coin was spent or the thing gone.
    LeftOff {
        who: PersonId,
        verb: VerbKey,
        start: Instant,
        at: Instant,
        whole: bool,
        done: bool,
    },
    /// \[NEW\] Hands of `by` on a wound of `whom` at `at` (`care`): pressed, dressed, a tourniquet loosened.
    Care {
        by: PersonId,
        whom: PersonId,
        kind: we_contracts::scales::AidKind,
        wound: we_contracts::keys::WoundId,
        degree: we_core::scale::Degree,
        at: Instant,
    },
    /// \[NEW\] `who`, who is driven from outside, was called at `at`: `by` needs him. `place`: where, None = beside him.
    Called {
        who: PersonId,
        by: PersonId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        place: Option<PlaceId>,
        what: crate::care::Call,
        at: Instant,
    },
    /// \[NEW\] Her pains began (`vital`); the child comes at `due`.
    Labour {
        who: PersonId,
        site: SiteId,
        due: Instant,
        at: Instant,
    },
    /// \[NEW\] A child was born in a simulated household (`vital::births`).
    PersonBorn {
        who: PersonId,
        mother: PersonId,
        father: Option<PersonId>,
        site: SiteId,
        sex: we_contracts::scales::Sex,
        name: Option<String>,
        at: Instant,
    },
    /// \[NEW\] A child was conceived (`vital`); it is due at `due`.
    Conceived {
        who: PersonId,
        father: PersonId,
        site: SiteId,
        due: Instant,
    },
    /// \[NEW\] Two people married; `head` is the head of their household.
    Wed {
        a: PersonId,
        b: PersonId,
        head: PersonId,
        site: SiteId,
    },
    /// \[NEW\] A child of a simulated household came of working age; `occupation` is the trade it took up.
    CameOfAge {
        who: PersonId,
        site: SiteId,
        occupation: Option<String>,
    },
    /// \[NEW\] A person completed another standard year of life.
    Birthday { who: PersonId, age: u32 },
    /// \[NEW\] The weather class of a site's local day differs from the day before
    /// (`vital::weather_day`), from the hours of the day: air temperature range in C, strongest wind, heaviest
    /// precipitation.
    Weather {
        site: SiteId,
        day: LocalDay,
        sky: String,
        was: Option<String>,
        air_c: (f64, f64),
        wind_m_s: f64,
        precip_mm_h: f64,
    },
    /// \[NEW\] A person set out for another settlement (`daily::road`).
    JourneyBegan {
        who: PersonId,
        from: SiteId,
        to: SiteId,
        depart: Instant,
        arrive: Instant,
        km: f64,
        mode: TravelMode,
    },
    /// \[NEW\] A person came to the settlement he travelled to.
    JourneyEnded {
        who: PersonId,
        site: SiteId,
        at: Instant,
    },
}

impl SimEvent {
    /// Stable kind tag (journal row kind).
    pub fn kind(&self) -> &'static str {
        match self {
            SimEvent::Action { .. } => "sim.action",
            SimEvent::PersonDied { .. } => "sim.person_died",
            SimEvent::FellIll { .. } => "sim.fell_ill",
            SimEvent::Body { .. } => "sim.body",
            SimEvent::Materialised { .. } => "sim.materialised",
            SimEvent::Arrived { .. } => "sim.arrived",
            SimEvent::Mind(_) => "sim.mind",
            SimEvent::Law { .. } => "sim.law",
            SimEvent::CaptivityEnded { .. } => "sim.captivity_ended",
            SimEvent::Attendance { .. } => "sim.attendance",
            SimEvent::ObligationBroken { .. } => "sim.obligation_broken",
            SimEvent::WarDeclared { .. } => "sim.war_declared",
            SimEvent::WarEnded { .. } => "sim.war_ended",
            SimEvent::RulerChanged { .. } => "sim.ruler_changed",
            SimEvent::Mustered { .. } => "sim.mustered",
            SimEvent::Drafted { .. } => "sim.drafted",
            SimEvent::Enlisted { .. } => "sim.enlisted",
            SimEvent::Displaced { .. } => "sim.displaced",
            SimEvent::HazardTold { .. } => "sim.hazard_told",
            SimEvent::OutOfFire { .. } => "sim.out_of_fire",
            SimEvent::HomeDamaged { .. } => "sim.home_damaged",
            SimEvent::ItemsLost { .. } => "sim.items_lost",
            SimEvent::ThingsLost { .. } => "sim.things_lost",
            SimEvent::ThingsBurnt { .. } => "sim.things_burnt",
            SimEvent::ThingsWet { .. } => "sim.things_wet",
            SimEvent::Made { .. } => "sim.made",
            SimEvent::Forgot { .. } => "sim.forgot",
            SimEvent::LodChanged { .. } => "sim.lod_changed",
            SimEvent::Rollup { .. } => "sim.rollup",
            SimEvent::RolledUp { .. } => "sim.rolled_up",
            SimEvent::Routed { .. } => "sim.routed",
            SimEvent::Applied { .. } => "sim.applied",
            SimEvent::Offence { .. } => "sim.offence",
            SimEvent::Gap { .. } => "sim.gap",
            SimEvent::Background { .. } => "sim.background",
            SimEvent::Hazard { .. } => "sim.hazard",
            SimEvent::CreatureDied { .. } => "sim.creature_died",
            SimEvent::Remains { .. } => "sim.remains",
            SimEvent::Buried { .. } => "sim.buried",
            SimEvent::LeftOff { .. } => "sim.left_off",
            SimEvent::Care { .. } => "sim.care",
            SimEvent::Called { .. } => "sim.called",
            SimEvent::Labour { .. } => "sim.labour",
            SimEvent::PersonBorn { .. } => "sim.person_born",
            SimEvent::Conceived { .. } => "sim.conceived",
            SimEvent::Wed { .. } => "sim.wed",
            SimEvent::CameOfAge { .. } => "sim.came_of_age",
            SimEvent::Birthday { .. } => "sim.birthday",
            SimEvent::Weather { .. } => "sim.weather",
            SimEvent::JourneyBegan { .. } => "sim.journey_began",
            SimEvent::JourneyEnded { .. } => "sim.journey_ended",
        }
    }
}

/// \[NEW\] (w1 4.2, ARCHITECTURE.md 5.5) SimEvent rows go into the shared event log as one payload kind;
/// the variant is the body's tag and `SimEvent::kind` its journal name.
impl we_core::event::EventPayload for SimEvent {
    const KIND: &'static str = "sim.event";
}

/// Event kinds of this crate with their audience (checked by we-world with `check_kinds`).
pub const KIND_AUDIENCES: &[(&str, we_core::event::Audience)] =
    &[("sim.event", we_core::event::Audience::Engine)];

impl SimEvent {
    /// The actor an event is about, for the envelope.
    pub fn actor(&self) -> Option<ActorId> {
        match self {
            SimEvent::Action { actor, .. } => Some(*actor),
            SimEvent::Arrived { who, .. } | SimEvent::Body { who, .. } => Some(*who),
            SimEvent::PersonDied { who, .. }
            | SimEvent::FellIll { who, .. }
            | SimEvent::Materialised { who, .. }
            | SimEvent::Attendance { who, .. }
            | SimEvent::Drafted { who, .. }
            | SimEvent::Enlisted { who, .. }
            | SimEvent::Displaced { who, .. }
            | SimEvent::OutOfFire { who, .. }
            | SimEvent::ItemsLost { who, .. }
            | SimEvent::Made { who, .. }
            | SimEvent::LodChanged { who, .. }
            | SimEvent::PersonBorn { who, .. }
            | SimEvent::Care { by: who, .. }
            | SimEvent::LeftOff { who, .. }
            | SimEvent::Called { who, .. }
            | SimEvent::Labour { who, .. }
            | SimEvent::CaptivityEnded { who, .. }
            | SimEvent::Conceived { who, .. }
            | SimEvent::Wed { a: who, .. }
            | SimEvent::CameOfAge { who, .. }
            | SimEvent::JourneyBegan { who, .. }
            | SimEvent::JourneyEnded { who, .. }
            | SimEvent::Birthday { who, .. }
            | SimEvent::Buried { who, .. }
            | SimEvent::Background { who, .. } => Some(ActorId::Person(*who)),
            SimEvent::Offence { actor, .. } => Some(ActorId::Person(*actor)),
            SimEvent::Remains { who, .. } => who.map(ActorId::Person),
            SimEvent::CreatureDied { id, .. } => Some(ActorId::Creature(*id)),
            _ => None,
        }
    }
    /// The place an event happened at, for the envelope.
    pub fn place(&self) -> Option<PlaceId> {
        match self {
            SimEvent::Arrived { place, .. } | SimEvent::OutOfFire { to: place, .. } => Some(*place),
            _ => None,
        }
    }
    /// The site an event belongs to, when the event names one.
    pub fn site(&self) -> Option<SiteId> {
        match self {
            SimEvent::Materialised { site, .. }
            | SimEvent::WarDeclared { site, .. }
            | SimEvent::WarEnded { site, .. }
            | SimEvent::RulerChanged { site, .. }
            | SimEvent::Mustered { site, .. }
            | SimEvent::HomeDamaged { site, .. }
            | SimEvent::HazardTold { site, .. }
            | SimEvent::ThingsLost { site, .. }
            | SimEvent::ThingsBurnt { site, .. }
            | SimEvent::ThingsWet { site, .. }
            | SimEvent::Buried { site, .. }
            | SimEvent::Conceived { site, .. }
            | SimEvent::Wed { site, .. }
            | SimEvent::CameOfAge { site, .. }
            | SimEvent::JourneyBegan { from: site, .. }
            | SimEvent::JourneyEnded { site, .. }
            | SimEvent::Rollup { site, .. }
            | SimEvent::RolledUp { site, .. }
            | SimEvent::Hazard { site, .. }
            | SimEvent::PersonBorn { site, .. }
            | SimEvent::Labour { site, .. }
            | SimEvent::Weather { site, .. } => Some(*site),
            _ => None,
        }
    }
}

/// Envelope of one SimEvent for the shared log (ARCHITECTURE.md 5.5). Gaps become the diagnostic
/// `core.gap` event (never shown to agents); every other row is a `sim.event` with its actor and place.
/// The scope is the event's site on `planet` when it names one, else `fallback`.
pub fn to_event(
    ev: &SimEvent,
    at: Instant,
    planet: Option<we_core::id::PlanetId>,
    fallback: we_core::event::Scope,
) -> Result<we_core::event::Event, we_core::canon::CanonError> {
    use we_core::event::{Event, GapReported, Scope};
    let scope = match (ev.site(), planet) {
        (Some(s), Some(p)) => Scope::Site(p, s),
        _ => fallback,
    };
    if let SimEvent::Gap { code } = ev {
        let (c, subject) = match code.split_once(':') {
            Some((c, s)) => (c.to_string(), Some(s.to_string())),
            None => (code.clone(), None),
        };
        return Event::new(at, scope, &GapReported { code: c, subject });
    }
    let mut e = Event::new(at, scope, ev)?;
    if let Some(a) = ev.actor() {
        e = e.by(a);
    }
    if let Some(p) = ev.place() {
        e = e.at_place(p);
    }
    Ok(e)
}

/// Writes a batch of SimEvents into an event sink in order; a row that cannot be canonicalised
/// becomes a diagnostic `core.bad_event` (never silently dropped).
pub fn emit_all(
    sink: &mut dyn FnMut(we_core::event::Event),
    evs: &[SimEvent],
    at: Instant,
    planet: Option<we_core::id::PlanetId>,
    fallback: we_core::event::Scope,
) {
    for ev in evs {
        match to_event(ev, at, planet, fallback) {
            Ok(e) => sink(e),
            Err(err) => {
                let bad = we_core::event::BadEvent {
                    kind: ev.kind().to_string(),
                    error: err.to_string(),
                };
                if let Ok(e) = we_core::event::Event::new(at, fallback, &bad) {
                    sink(e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::event::Scope;

    fn action(verb: &str, target: Option<TargetRef>, versus: Option<ActorId>) -> SimEvent {
        SimEvent::Action {
            n: 1,
            actor: ActorId::Person(PersonId(1)),
            verb: VerbKey::new(verb).expect("verb"),
            target,
            versus,
            key: String::new(),
            done: false,
            code: None,
            cost: Cost::minutes(1),
            check: None,
            degree: None,
            start: Instant::at_minute(5),
            end: Instant::at_minute(6),
            forced: false,
        }
    }

    /// w1 3.7.1 step 10: the logged row names the target and the opponent. A row without them has
    /// neither key and still decodes, as do rows written before the fields existed.
    #[test]
    fn an_action_row_names_its_target_and_opponent() {
        let other = ActorId::Person(PersonId(2));
        let at = Instant::at_minute(6);
        for (ev, named) in [
            (
                action("wrestle", Some(TargetRef::Actor(other)), Some(other)),
                true,
            ),
            (action("sleep", None, None), false),
        ] {
            let e = to_event(&ev, at, None, Scope::World).expect("event");
            let row = e.body.get("action").expect("action row");
            assert_eq!(row.get("target").is_some(), named, "{row}");
            assert_eq!(row.get("versus").is_some(), named, "{row}");
            assert_eq!(e.decode::<SimEvent>().expect("decode"), Some(ev));
        }
    }

    /// The new rows name who they are about and the site they belong to, so the envelope finds both.
    #[test]
    fn the_rows_of_lives_and_journeys_name_their_person_and_site() {
        let site = |n| SiteId {
            cell: we_core::id::CellId(n),
            nth: 0,
        };
        let (me, at) = (PersonId(1), Instant::at_minute(9));
        let rows = [
            (
                SimEvent::Conceived {
                    who: me,
                    father: PersonId(2),
                    site: site(3),
                    due: at,
                },
                Some(site(3)),
                "sim.conceived",
            ),
            (
                SimEvent::Wed {
                    a: me,
                    b: PersonId(2),
                    head: PersonId(2),
                    site: site(3),
                },
                Some(site(3)),
                "sim.wed",
            ),
            (
                SimEvent::CameOfAge {
                    who: me,
                    site: site(3),
                    occupation: None,
                },
                Some(site(3)),
                "sim.came_of_age",
            ),
            (
                SimEvent::JourneyBegan {
                    who: me,
                    from: site(4),
                    to: site(5),
                    depart: at,
                    arrive: at,
                    km: 1.0,
                    mode: TravelMode::Foot,
                },
                Some(site(4)),
                "sim.journey_began",
            ),
            (
                SimEvent::JourneyEnded {
                    who: me,
                    site: site(5),
                    at,
                },
                Some(site(5)),
                "sim.journey_ended",
            ),
            (
                SimEvent::CaptivityEnded {
                    who: me,
                    by: "escape".to_string(),
                },
                None,
                "sim.captivity_ended",
            ),
            (
                SimEvent::Body {
                    who: ActorId::Person(me),
                    at,
                    kind: "collapse".to_string(),
                    detail: None,
                    cause: None,
                },
                None,
                "sim.body",
            ),
        ];
        for (ev, place, kind) in rows {
            assert_eq!(
                (ev.actor(), ev.site(), ev.kind()),
                (Some(ActorId::Person(me)), place, kind)
            );
        }
        let lost = SimEvent::ThingsLost {
            site: site(3),
            place: "p".to_string(),
            goods: vec![],
            cause: "flood".to_string(),
        };
        assert_eq!(
            (lost.actor(), lost.site(), lost.kind()),
            (None, Some(site(3)), "sim.things_lost")
        );
    }
}
