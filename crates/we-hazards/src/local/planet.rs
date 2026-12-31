//! Events of the planet schedule (`CataclysmWorld`) as the ledger of a site takes them. The schedule alone holds the
//! quakes from `LOCAL_MW_TOP` on, the waves of the sea, the eruptions and the explosions: a site makes none of its
//! own.

use super::consequence::BuildingClass;
use super::day::{u01, wet_from, TSUNAMI_MIN_M};
use super::site::Site;
use super::types::{AbsMinute, DayHours, HazardEvent, HazardKind, WorldDay};
use crate::cataclysm::{Coming, Field, NodeKind, SiteNode};
use crate::physics::quake::{collapse_share, quake_level, FELT_MMI};
use crate::physics::volcano::{
    ash_collapse_share, pyroclastic_radius_km, vei_of_volume, RoofClass,
};
use we_checks::DiceSource;
use we_core::math::round_to;

/// Overpressure from which a blast is an event of the site, psi (light damage, death share above 0).
pub const BLAST_MIN_PSI: f64 = 1.0;
/// Ash from which an eruption is an event of the site, m.
pub const ASH_MIN_M: f64 = 0.001;

/// Damage level 0..=4 of an overpressure [unverified].
pub fn blast_level(psi: f64) -> u8 {
    [1.0, 2.0, 3.0, 5.0]
        .iter()
        .filter(|edge| psi >= **edge)
        .count() as u8
}

/// Share of the buildings of a class that an overpressure brings down [unverified]: none at the first number, all at
/// the second. The first pair is that of the damage of a chain (`chain::damage_weight`).
pub fn blast_collapse_share(psi: f64, class: BuildingClass) -> f64 {
    let (lo, hi) = if class == BuildingClass::Concrete {
        (2.0, 10.0)
    } else {
        (1.0, 5.0)
    };
    ((psi - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// The event a node of the schedule is for a site, from the minute `start` of the ledger. The id holds the node, so its
/// rolls are the same whether the day is lived or skipped. None: too weak to be an event here, or a kind of node that
/// does nothing to a site within a day. Of an eruption the rain is not known yet: `in_weather` adds it.
pub fn planet_event(
    n: &SiteNode,
    start: AbsMinute,
    site: &Site,
    day_min: i64,
    dice: &DiceSource,
) -> Option<HazardEvent> {
    let day_min = day_min.max(1);
    let (data, dur_min) = match &n.field {
        Field::Mmi { mw, .. } if n.value >= FELT_MMI => (
            HazardKind::Quake {
                mw: round_to(*mw, 2),
                dist_km: round_to(n.dist_km, 2),
                mmi: round_to(n.value, 2),
                collapse: round_to(collapse_share(n.value), 4),
                main: n.kind != NodeKind::Aftershock,
                level: quake_level(n.value),
            },
            1,
        ),
        // the reach inland is already in the value of the node (`field_at`); ground above the wave stays dry
        Field::WaveQuake { .. } | Field::WaveImpact { .. }
            if n.value > TSUNAMI_MIN_M && n.value > site.elev_m =>
        {
            (
                HazardKind::Tsunami {
                    wave_m: round_to(n.value, 2),
                    death: round_to(n.death, 4),
                },
                30,
            )
        }
        Field::Ash { volume_km3 } => {
            // The death share inside the radius of the flows is the share of the directions they take: the site is in
            // their way or not.
            let pyro = n.dist_km <= pyroclastic_radius_km(*volume_km3)
                && u01(dice, (n.node.as_str(), "pyro")) < n.death;
            if n.value < ASH_MIN_M && !pyro {
                return None;
            }
            let vei = vei_of_volume(*volume_km3);
            let data = HazardKind::Eruption {
                vei: round_to(vei, 2),
                dist_km: round_to(n.dist_km, 2),
                wet: false,
                ash_m: round_to(n.value, 4),
                collapse: 0.0,
                pyro,
                death: if pyro { 1.0 } else { 0.0 },
            };
            (data, day_min)
        }
        Field::Blast { .. } | Field::Targets { .. }
            if n.value >= BLAST_MIN_PSI || n.death > 0.0 =>
        {
            (
                HazardKind::Blast {
                    psi: round_to(n.value, 2),
                    death: round_to(n.death, 4),
                    collapse: round_to(blast_collapse_share(n.value, BuildingClass::Timber), 4),
                    level: blast_level(n.value),
                },
                1,
            )
        }
        _ => return None,
    };
    let day = start.div_euclid(day_min);
    let id = format!("{}.d{day}.{}", data.code(), n.node);
    Some(HazardEvent {
        id,
        day,
        minute: start.rem_euclid(day_min),
        dur_min,
        near: true,
        start,
        data,
    })
}

/// The signs of an eruption to come, as an event of `day`; `erupts` is the minute of the ledger at which it breaks out.
/// None on the day of the eruption and after it.
pub fn volcano_signs(
    c: &Coming,
    erupts: AbsMinute,
    day: WorldDay,
    day_min: i64,
) -> Option<HazardEvent> {
    let day_min = day_min.max(1);
    let days_left = u32::try_from(erupts.div_euclid(day_min) - day)
        .ok()
        .filter(|n| *n > 0)?;
    let data = HazardKind::VolcanoSigns {
        days_left,
        dist_km: round_to(c.dist_km, 2),
    };
    Some(HazardEvent {
        id: format!("volcano_signs.d{day}.{}", c.event),
        day,
        minute: 0,
        dur_min: day_min,
        near: true,
        start: day * day_min,
        data,
    })
}

/// The event in the weather of its day: rain makes ash heavier. Every other event does not ask the weather.
pub fn in_weather(ev: &HazardEvent, hours: &DayHours, g_m_s2: f64) -> HazardEvent {
    let mut out = ev.clone();
    if let HazardKind::Eruption {
        wet,
        ash_m,
        collapse,
        ..
    } = &mut out.data
    {
        *wet = wet_from(hours, ev.minute);
        *collapse = round_to(
            ash_collapse_share(*ash_m, g_m_s2, *wet, RoofClass::Timber),
            4,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cataclysm::{EventId, HazardChannel, Kind};
    use crate::local::types::HazardHour;
    use crate::physics::volcano::ash_thickness_m;
    use we_core::id::WorldSeed;
    use we_planet::Biome;

    const DAY: i64 = 1440;

    fn node(
        kind: NodeKind,
        channel: HazardChannel,
        value: f64,
        death: f64,
        dist_km: f64,
        field: Field,
    ) -> SiteNode {
        SiteNode {
            node: "F0:x".into(),
            event: EventId::Forced {
                i: 0,
                kind: Kind::Earthquake,
            },
            kind,
            channel,
            start: 1.0,
            end: 1.1,
            value,
            death,
            dist_km,
            field,
        }
    }

    fn site(elev_m: f64) -> Site {
        Site {
            elev_m,
            coast_km: Some(1.0),
            ..Site::flat(Biome::Grassland)
        }
    }

    fn at(n: &SiteNode, s: &Site) -> Option<HazardEvent> {
        planet_event(
            n,
            3 * DAY + 77,
            s,
            DAY,
            &DiceSource::new(WorldSeed(1), we_checks::DiceScope::Hazard),
        )
    }

    #[test]
    fn a_shock_of_the_schedule_is_a_quake_of_the_site() {
        let field = Field::Mmi {
            mw: 8.5,
            rupture_km: 200.0,
            r_eq_km: 60.0,
            standoff_km: 0.0,
            depth_km: 10.0,
        };
        // Mw 8.5 felt at an effective 100 km: 1.5 x 8.5 - 3.5 x 2 + 3 = 8.75, share of houses 10 x 10^(-2.4375)
        let mut n = node(
            NodeKind::Earthquake,
            HazardChannel::Shaking,
            8.75,
            0.00365,
            120.0,
            field,
        );
        let ev = at(&n, &site(5.0)).unwrap();
        assert_eq!(
            (
                ev.id.as_str(),
                ev.day,
                ev.minute,
                ev.start,
                ev.dur_min,
                ev.near
            ),
            ("quake.d3.F0:x", 3, 77, 3 * DAY + 77, 1, true)
        );
        assert_eq!(
            ev.data,
            HazardKind::Quake {
                mw: 8.5,
                dist_km: 120.0,
                mmi: 8.75,
                collapse: 0.0365,
                main: true,
                level: 4
            }
        );
        assert_eq!(ev.sequence(), None);
        n.kind = NodeKind::Aftershock;
        n.node = "F0:x/aftershock3".into();
        assert_eq!(
            at(&n, &site(5.0)).unwrap().sequence().as_deref(),
            Some("F0:x")
        );
        n.value = FELT_MMI - 0.01;
        assert!(at(&n, &site(5.0)).is_none(), "not felt");
    }

    #[test]
    fn a_wave_needs_ground_lower_than_itself() {
        let field = Field::WaveQuake {
            mw: 9.0,
            deep_m: 4000.0,
        };
        let n = node(
            NodeKind::Tsunami,
            HazardChannel::Wave,
            20.0,
            0.255,
            50.0,
            field.clone(),
        );
        let ev = at(&n, &site(3.0)).unwrap();
        assert_eq!(
            (ev.data.clone(), ev.dur_min),
            (
                HazardKind::Tsunami {
                    wave_m: 20.0,
                    death: 0.255
                },
                30
            )
        );
        assert!(at(&n, &site(25.0)).is_none());
        assert!(at(
            &node(
                NodeKind::Tsunami,
                HazardChannel::Wave,
                TSUNAMI_MIN_M,
                0.0,
                50.0,
                field
            ),
            &site(0.0)
        )
        .is_none());
    }

    #[test]
    fn a_blast_and_what_it_brings_down() {
        let field = Field::Blast {
            yield_kt: 100.0,
            height_km: 0.0,
        };
        let of = |psi: f64, death: f64| {
            at(
                &node(
                    NodeKind::StationFall,
                    HazardChannel::Blast,
                    psi,
                    death,
                    2.0,
                    field.clone(),
                ),
                &site(5.0),
            )
        };
        assert_eq!(
            of(3.0, 0.27).unwrap().data,
            HazardKind::Blast {
                psi: 3.0,
                death: 0.27,
                collapse: 0.5,
                level: 3
            }
        );
        assert!(of(0.5, 0.0).is_none());
        // a city under many bursts: people of it die where this site itself has little pressure
        assert_eq!(
            of(0.5, 0.1).unwrap().data,
            HazardKind::Blast {
                psi: 0.5,
                death: 0.1,
                collapse: 0.0,
                level: 0
            }
        );
        assert_eq!(
            [0.9, 1.0, 2.0, 3.0, 4.9, 5.0].map(blast_level),
            [0, 1, 2, 3, 3, 4]
        );
        assert_eq!(
            [1.0, 5.0, 9.0].map(|p| blast_collapse_share(p, BuildingClass::Masonry)),
            [0.0, 1.0, 1.0]
        );
        assert_eq!(
            [2.0, 6.0, 10.0].map(|p| blast_collapse_share(p, BuildingClass::Concrete)),
            [0.0, 0.5, 1.0]
        );
    }

    #[test]
    fn an_eruption_its_ash_its_flows_and_its_rain() {
        let field = Field::Ash { volume_km3: 10.0 };
        // VEI 6 at 100 km: 0.857 x exp(-100 / 43.09) = 0.0842 m
        let ash = ash_thickness_m(10.0, 100.0);
        assert!((ash - 0.0842).abs() < 2e-4, "{ash}");
        let far = node(
            NodeKind::Volcano,
            HazardChannel::Ash,
            ash,
            0.0,
            100.0,
            field.clone(),
        );
        let ev = at(&far, &site(5.0)).unwrap();
        let HazardKind::Eruption {
            vei,
            wet,
            ash_m,
            collapse,
            pyro,
            death,
            ..
        } = ev.data
        else {
            panic!("{ev:?}")
        };
        assert_eq!(
            (vei, wet, ash_m, collapse, pyro, death),
            (6.0, false, round_to(ash, 4), 0.0, false, 0.0)
        );
        assert_eq!(ev.dur_min, DAY);
        assert!(at(
            &SiteNode {
                value: 0.0005,
                dist_km: 900.0,
                ..far
            },
            &site(5.0)
        )
        .is_none());

        // inside the radius of the flows (17.2 km) a share of the places lies in their way
        let near = node(NodeKind::Volcano, HazardChannel::Ash, 0.6, 0.2, 10.0, field);
        let hit = (0..1000).filter(|k| matches!(at(&SiteNode { node: format!("F{k}:v"), ..near.clone() }, &site(5.0)).unwrap().data, HazardKind::Eruption { pyro: true, death, .. } if death == 1.0)).count();
        assert!((150..=250).contains(&hit), "{hit}");

        // rain from the hour of the eruption on makes the ash heavy
        let ev = at(&SiteNode { value: 0.3, ..near }, &site(5.0)).unwrap();
        let mut hours = DayHours::from(vec![HazardHour::calm(15.0, 60.0); 24]);
        let load = |hours: &DayHours| match in_weather(&ev, hours, 9.81).data {
            HazardKind::Eruption { wet, collapse, .. } => (wet, collapse),
            other => panic!("{other:?}"),
        };
        let dry = load(&hours);
        hours.rows[0].rain_mm = 5.0;
        assert_eq!(load(&hours), dry, "the rain was over at 01:17");
        hours.rows[1].rain_mm = 5.0;
        let wet = load(&hours);
        assert!(!dry.0 && wet.0 && wet.1 > dry.1, "{dry:?} {wet:?}");
        assert_eq!(
            wet.1,
            round_to(ash_collapse_share(0.3, 9.81, true, RoofClass::Timber), 4)
        );
        let quake = HazardEvent {
            data: HazardKind::Tsunami {
                wave_m: 3.0,
                death: 0.1,
            },
            ..ev.clone()
        };
        assert_eq!(in_weather(&quake, &hours, 9.81), quake);
    }

    #[test]
    fn the_signs_count_the_days_to_the_eruption() {
        let event = EventId::Forced {
            i: 0,
            kind: Kind::Volcano,
        };
        let c = Coming {
            event,
            t: 1.0,
            lead_years: 0.05,
            dist_km: 40.123,
        };
        let ev = volcano_signs(&c, 5 * DAY + 30, 3, DAY).unwrap();
        assert_eq!(ev.id, format!("volcano_signs.d3.{event}"));
        assert_eq!((ev.minute, ev.dur_min, ev.start), (0, DAY, 3 * DAY));
        assert_eq!(
            ev.data,
            HazardKind::VolcanoSigns {
                days_left: 2,
                dist_km: 40.12
            }
        );
        assert!(
            volcano_signs(&c, 5 * DAY + 30, 5, DAY).is_none()
                && volcano_signs(&c, 5 * DAY + 30, 6, DAY).is_none()
        );
    }
}
