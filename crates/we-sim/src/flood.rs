//! Flood water at the places of a site: what the hazard ledger has standing there, for roads, ground and scenes.
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use std::collections::BTreeMap;
use we_body::locomotion::{speed_ms, Gait, Ground, MoveEnv, MoverView};
use we_contracts::body::BodyEnv;
use we_contracts::scales::Surface;
use we_core::id::{PersonId, PlaceId, SiteId};
use we_core::time::Instant;
use we_hazards::local::{self as hz, FloodedPlace};

/// The deepest water standing at the place now; None = dry.
pub fn at(st: &WorldState, site: SiteId, place: PlaceId, now: Instant) -> Option<&FloodedPlace> {
    let s = st.sites.get(site)?;
    hz::flood_at(&s.hazards, place, s.ledger_minute(st.epoch, now))
}

/// Does water stand anywhere in the site now?
pub fn any(st: &WorldState, site: SiteId, at: Instant) -> bool {
    st.sites.get(site).is_some_and(|s| {
        let m = s.ledger_minute(st.epoch, at);
        s.hazards.water.iter().any(|w| w.from <= m && m < w.until)
    })
}

/// The ground of a mover with the flood over it.
pub fn wet_ground(m: MoveEnv, w: Option<&FloodedPlace>) -> MoveEnv {
    match w {
        Some(w) => MoveEnv {
            depth_m: w.depth_m,
            ground: Ground::from(Surface::ShallowWater),
            ..m
        },
        None => m,
    }
}

/// A body environment with the flood over it. The temperature of the water is not known here (water_c stays None).
pub fn wet_env(e: BodyEnv, w: Option<&FloodedPlace>) -> BodyEnv {
    match w {
        Some(w) => BodyEnv {
            depth_m: Some(w.depth_m),
            flow_ms: Some(w.flow_ms),
            flow_to: None,
            water_c: None,
            surface: Some(Surface::ShallowWater),
            ..e
        },
        None => e,
    }
}

/// How fast who walks at each flooded place of his site, m/s; 0 = closed to him: there he would have to swim, or the current
/// takes his feet away. Empty = nothing is flooded. None = his speed is unknown.
pub fn wading(
    st: &WorldState,
    or: &WorldOracles,
    who: PersonId,
    at: Instant,
    outside: &BodyEnv,
) -> Option<BTreeMap<PlaceId, f64>> {
    let s = st.sites.get(st.people.get(who)?.core.site)?;
    let wet = hz::floods_now(&s.hazards, s.ledger_minute(st.epoch, at));
    if wet.is_empty() {
        return Some(BTreeMap::new());
    }
    let mover = MoverView {
        lying: false,
        ..crate::oracles::mover_of(st, or, who, at)?
    };
    let dry = MoveEnv::from_body_env(outside);
    Some(
        wet.into_iter()
            .map(|(p, w)| {
                let holds = we_contracts::env::feet_hold(
                    w.depth_m,
                    w.flow_ms,
                    mover.height_m,
                    mover.mass_kg,
                    or.body.cfg.swim_depth_frac,
                );
                let ms = if holds {
                    speed_ms(
                        &mover,
                        Gait::Walk,
                        &wet_ground(dry.clone(), Some(w)),
                        &or.body,
                    )
                } else {
                    0.0
                };
                (p, ms)
            })
            .collect(),
    )
}
