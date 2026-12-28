//! Local time per site (w1 3.1, 8.8): one `DayClock` per settlement longitude, one `LocalDay`.
use serde::{Deserialize, Serialize};
use we_core::id::WorldSeed;
use we_core::time::{DayClock, Epoch, Span};
use we_sky::calendar::Calendar;
use we_sky::error::SkyResult;

/// \[NEW\] The local solar day of a site and its shift by longitude, exact to the ms.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SiteDay {
    /// One local day: `at + (-len)` is one day before `at`.
    pub len: Span,
    /// The longitude the clock of the site is shifted by, degrees; not the longitude of the map on a planet whose
    /// calendar day packs several solar days, or whose sun runs backwards.
    pub shift_deg: f64,
}

impl SiteDay {
    /// The day of a planet at a longitude, by the one calendar of the world: packed fast days, a sun that runs
    /// backwards and the conventional day of a planet without a solar day are its rules, not ours.
    pub fn of_planet(cal: &Calendar, lon_deg: f64) -> SkyResult<SiteDay> {
        let c = cal.day_clock(Epoch::default(), lon_deg)?;
        Ok(SiteDay {
            len: c.solar_day,
            shift_deg: c.lon_deg,
        })
    }
    /// A day of whole minutes: a world without a planet.
    pub fn unit(day_min: u32, lon_deg: f64) -> SiteDay {
        SiteDay {
            len: Span::minutes(i64::from(day_min.max(1))),
            shift_deg: if lon_deg.is_finite() { lon_deg } else { 0.0 },
        }
    }
    pub fn clock(&self, epoch: Epoch) -> DayClock {
        DayClock {
            epoch: epoch.origin,
            solar_day: self.len,
            lon_deg: self.shift_deg,
        }
    }
    /// The day in whole minutes, rounded.
    pub fn minutes(&self) -> u32 {
        self.clock(Epoch::default()).day_minutes()
    }
}

/// Week offset of a world (w1 3.1 `week_of`), shared with we-mind's calendar.
pub fn week_calendar(seed: WorldSeed) -> we_mind::person::work::WeekCalendar {
    we_mind::person::work::WeekCalendar::of_seed(seed)
}

/// Shift moved earlier by the commute (w1 3.14, test 28). `shift` is in standard minutes
/// (1440 per day), `road` in local minutes.
pub fn shift_with_road(
    shift: Option<(u16, u16)>,
    road: u32,
    day_minutes: u32,
) -> Option<(u16, u16)> {
    let (a, b) = shift?;
    if day_minutes == 0 {
        return Some((a, b));
    }
    let lead = i64::from(road) * 1440 / i64::from(day_minutes);
    let len = (i64::from(b) - i64::from(a)).rem_euclid(1440);
    if lead <= 0 || road >= day_minutes || lead + len >= 1440 {
        return Some((a, b));
    }
    Some(((i64::from(a) - lead).rem_euclid(1440) as u16, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::time::Instant;

    #[test]
    fn commute_moves_shift_start() {
        assert_eq!(
            shift_with_road(Some((540, 1020)), 0, 1440),
            Some((540, 1020))
        );
        assert_eq!(shift_with_road(None, 30, 1440), None);
        assert_eq!(
            shift_with_road(Some((540, 1020)), 45, 1440),
            Some((495, 1020))
        );
        assert_eq!(
            shift_with_road(Some((540, 1020)), 60, 2880),
            Some((510, 1020))
        );
        assert_eq!(
            shift_with_road(Some((10, 480)), 30, 1440),
            Some((1420, 480))
        );
        assert_eq!(
            shift_with_road(Some((540, 1020)), 1440, 1440),
            Some((540, 1020))
        );
        assert_eq!(shift_with_road(Some((0, 1400)), 100, 1440), Some((0, 1400)));
    }

    /// The length and the shift of the day are the calendar's, to the ms.
    #[test]
    fn a_site_day_is_the_day_of_the_calendar() {
        let sys = we_sky::system::build_system(
            &we_sky::system::earth_spec(),
            we_core::rng::Stream::root(WorldSeed(3)),
        )
        .expect("sky");
        let cal = Calendar::new(&sys, Default::default());
        let e = Epoch {
            origin: Instant::at_minute(77),
        };
        for lon in [0.0, 30.0, -170.0] {
            let day = SiteDay::of_planet(&cal, lon).expect("day");
            assert_eq!(day.clock(e), cal.day_clock(e, lon).expect("clock"));
            assert_eq!(day.minutes(), day.clock(e).day_minutes());
        }
        assert!(SiteDay::of_planet(&cal, f64::NAN).is_err());
        // Without a planet a day is whole minutes, and a longitude nobody knows shifts nothing.
        assert_eq!(
            SiteDay::unit(0, f64::NAN),
            SiteDay {
                len: Span::minutes(1),
                shift_deg: 0.0
            }
        );
    }

    #[test]
    fn local_time_by_longitude() {
        // w1 6.4: lon 90, 24 h day: minute 1079 -> (1439, day 0); 1080 -> (0, day 1).
        let c = SiteDay::unit(1440, 90.0).clock(Epoch::default());
        let a = c.local(Instant::at_minute(1079));
        let b = c.local(Instant::at_minute(1080));
        assert_eq!((a.minute, a.day.0), (1439, 0));
        assert_eq!((b.minute, b.day.0), (0, 1));
        let c0 = SiteDay::unit(1440, 0.0).clock(Epoch::default());
        let c180 = SiteDay::unit(1440, 180.0).clock(Epoch::default());
        for m in [0i64, 333, 7217] {
            let d = (i64::from(c180.local(Instant::at_minute(m)).minute)
                - i64::from(c0.local(Instant::at_minute(m)).minute))
            .rem_euclid(1440);
            assert_eq!(d, 720);
        }
    }
}
