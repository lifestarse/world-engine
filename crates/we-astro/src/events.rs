//! Typed event payloads of we-astro for the world ledger (kinds "astro.<name>").
//!
//! The stars and orbits code returns data; the world layer turns it into ledger events with these
//! payloads. `KIND_AUDIENCES` lists every kind for the workspace-wide uniqueness check.

use crate::orbits::{Approach, Eclipse, OrbitEvent, ScheduledImpact, StarSystem};
use crate::stars::{Era, Flare, HostSignal, SevereRecord, StageChange, TransientEvent};
use serde::{Deserialize, Serialize};
use we_core::event::{Audience, EventPayload};

/// A transient (supernova, nova, burst...) happened in the galaxy (p1 3.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Transient(pub TransientEvent);
impl EventPayload for Transient {
    const KIND: &'static str = "astro.transient";
}

/// A transient severe for the home planet's biosphere (p1 3.6).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SevereRadiation(pub SevereRecord);
impl EventPayload for SevereRadiation {
    const KIND: &'static str = "astro.severe_radiation";
}

/// The cosmic era changed (p1 3.1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EraChanged {
    pub t_yr: f64,
    pub from: Era,
    pub to: Era,
}
impl EventPayload for EraChanged {
    const KIND: &'static str = "astro.era_changed";
}

/// \[NEW\] The host star entered a new evolutionary stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostStarStageChanged(pub StageChange);
impl EventPayload for HostStarStageChanged {
    const KIND: &'static str = "astro.host_star_stage_changed";
}

/// \[NEW\] The habitable zone of the host star moved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HabitableZoneShift {
    pub t_yr: f64,
    pub inner_au: f64,
    pub outer_au: f64,
}
impl EventPayload for HabitableZoneShift {
    const KIND: &'static str = "astro.habitable_zone_shift";
}

/// \[NEW\] The host star's luminosity changed noticeably.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InsolationChanged {
    pub t_yr: f64,
    pub from_lsun: f64,
    pub to_lsun: f64,
}
impl EventPayload for InsolationChanged {
    const KIND: &'static str = "astro.insolation_changed";
}

/// \[NEW\] A flare of the host star.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StellarFlare(pub Flare);
impl EventPayload for StellarFlare {
    const KIND: &'static str = "astro.stellar_flare";
}

/// A collision recorded in a planetary system (p2 3.17).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Collision(pub OrbitEvent);
impl EventPayload for Collision {
    const KIND: &'static str = "astro.collision";
}

/// A system body that was destroyed as an impactor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImpactorDestroyed {
    pub id: String,
    pub t_yr: f64,
    pub body: String,
    pub impact_on: String,
}
impl EventPayload for ImpactorDestroyed {
    const KIND: &'static str = "astro.impactor_destroyed";
}

/// A moon accreted from an impact disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoonBorn {
    pub name: String,
    pub parent: String,
    pub t_yr: f64,
}
impl EventPayload for MoonBorn {
    const KIND: &'static str = "astro.moon_born";
}

/// A ring formed from an impact disk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RingFormed {
    pub parent: String,
    pub mass_kg: f64,
    pub t_yr: f64,
}
impl EventPayload for RingFormed {
    const KIND: &'static str = "astro.ring_formed";
}

/// \[NEW\] A small body passed close to a planet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CloseApproach(pub Approach);
impl EventPayload for CloseApproach {
    const KIND: &'static str = "astro.close_approach";
}

/// \[NEW\] An impact of a small body (scheduler draw or catalogue approach).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Impact(pub ScheduledImpact);
impl EventPayload for Impact {
    const KIND: &'static str = "astro.impact";
}

/// \[NEW\] A catalogue small body left the world (it hit something).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmallBodyRemoved {
    pub id: String,
    pub t_yr: f64,
}
impl EventPayload for SmallBodyRemoved {
    const KIND: &'static str = "astro.small_body_removed";
}

/// \[NEW\] (p2 7.3) the generator returned a system that failed the secular stability check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemUnstable {
    pub name: String,
    pub attempts: u32,
}
impl EventPayload for SystemUnstable {
    const KIND: &'static str = "astro.system_unstable";
    const AUDIENCE: Audience = Audience::Diagnostics;
}

/// \[NEW\] An eclipse seen from a planet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EclipseSeen(pub Eclipse);
impl EventPayload for EclipseSeen {
    const KIND: &'static str = "astro.eclipse";
}

/// Every event kind of the crate with its audience.
pub const KIND_AUDIENCES: &[(&str, Audience)] = &[
    (Transient::KIND, Transient::AUDIENCE),
    (SevereRadiation::KIND, SevereRadiation::AUDIENCE),
    (EraChanged::KIND, EraChanged::AUDIENCE),
    (HostStarStageChanged::KIND, HostStarStageChanged::AUDIENCE),
    (HabitableZoneShift::KIND, HabitableZoneShift::AUDIENCE),
    (InsolationChanged::KIND, InsolationChanged::AUDIENCE),
    (StellarFlare::KIND, StellarFlare::AUDIENCE),
    (Collision::KIND, Collision::AUDIENCE),
    (ImpactorDestroyed::KIND, ImpactorDestroyed::AUDIENCE),
    (MoonBorn::KIND, MoonBorn::AUDIENCE),
    (RingFormed::KIND, RingFormed::AUDIENCE),
    (CloseApproach::KIND, CloseApproach::AUDIENCE),
    (Impact::KIND, Impact::AUDIENCE),
    (SmallBodyRemoved::KIND, SmallBodyRemoved::AUDIENCE),
    (SystemUnstable::KIND, SystemUnstable::AUDIENCE),
    (EclipseSeen::KIND, EclipseSeen::AUDIENCE),
];

/// Ledger payloads of the events an `apply_collision` call wrote.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CollisionPayloads {
    pub collisions: Vec<Collision>,
    pub destroyed: Vec<ImpactorDestroyed>,
    pub moons: Vec<MoonBorn>,
    pub rings: Vec<RingFormed>,
}

pub fn collision_payloads(written: &[OrbitEvent]) -> CollisionPayloads {
    let mut out = CollisionPayloads::default();
    for e in written {
        if let Some(on) = &e.impact_on {
            if e.destroyed == Some(true) {
                out.destroyed.push(ImpactorDestroyed { id: e.id.clone(), t_yr: e.t_yr, body: e.target.clone(), impact_on: on.clone() });
            }
        }
        if let Some(m) = &e.new_moon {
            out.moons.push(MoonBorn { name: m.clone(), parent: e.target.clone(), t_yr: e.t_yr });
        }
        if let Some(mass) = e.ring_mass_kg {
            out.rings.push(RingFormed { parent: e.target.clone(), mass_kg: mass, t_yr: e.t_yr });
        }
        out.collisions.push(Collision(e.clone()));
    }
    out
}

/// Host-star signals as ledger payloads.
pub enum HostPayload {
    Stage(HostStarStageChanged),
    Insolation(InsolationChanged),
    Zone(HabitableZoneShift),
}

pub fn host_payload(s: &HostSignal) -> HostPayload {
    match s {
        HostSignal::StageChanged(c) => HostPayload::Stage(HostStarStageChanged(c.clone())),
        HostSignal::InsolationChanged { t_yr, from_lsun, to_lsun } => HostPayload::Insolation(InsolationChanged { t_yr: *t_yr, from_lsun: *from_lsun, to_lsun: *to_lsun }),
        HostSignal::HabitableZoneShift { t_yr, inner_au, outer_au } => HostPayload::Zone(HabitableZoneShift { t_yr: *t_yr, inner_au: *inner_au, outer_au: *outer_au }),
    }
}

/// The stability note of a generated system, if it failed.
pub fn unstable_note(sys: &StarSystem) -> Option<SystemUnstable> {
    (sys.stable_secular == Some(false)).then(|| SystemUnstable { name: sys.name.clone(), attempts: sys.generation_attempt.map_or(0, |a| a + 1) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orbits::{collision_outcome, solar_system, CollisionInput};
    use we_core::event::{EventBuf, EventSink, Scope};
    use we_core::time::Instant;

    #[test]
    fn kinds_are_unique_and_well_formed() {
        assert_eq!(we_core::event::check_kinds(&[KIND_AUDIENCES, we_core::event::KIND_AUDIENCES]), Ok(()));
        assert!(KIND_AUDIENCES.iter().all(|(k, _)| k.starts_with("astro.")));
    }

    #[test]
    fn collision_events_round_trip_through_the_ledger() {
        let sys = solar_system();
        let o = collision_outcome(&CollisionInput::new(5.9722e24, 0.11 * 5.9722e24, 10.0, 0.72)).unwrap();
        let (_, written) = sys.apply_collision("Earth", &o, 10.0, None).unwrap();
        let p = collision_payloads(&written);
        assert_eq!(p.collisions.len(), 1);
        assert_eq!(p.moons.len(), 1);
        let mut buf = EventBuf::new();
        buf.emit(Instant::at_minute(1), Scope::World, &p.collisions[0]);
        buf.emit(Instant::at_minute(1), Scope::World, &p.moons[0]);
        let back: Vec<Collision> = buf.of::<Collision>().map(|(_, e)| e).collect();
        assert_eq!(back, p.collisions);
        assert_eq!(buf.of::<MoonBorn>().count(), 1);
    }
}
