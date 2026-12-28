//! Local time per site (w1 3.1, 8.8): one `DayClock` per settlement longitude, one `LocalDay`.
use we_core::id::WorldSeed;
use we_core::time::{DayClock, Instant, LocalTime, Span};

/// Day length in minutes from the planet's solar day (w1 3.1). `unit_day_min` is the unit day of the world,
/// the time unit people count by where the sun gives none: on a tidally locked planet and where the day is
/// unknown, not finite or not positive.
pub fn day_minutes(solar_day_h: Option<f64>, tidally_locked: bool, unit_day_min: u32) -> u32 {
    match solar_day_h {
        Some(h) if h.is_finite() && h > 0.0 && !tidally_locked => ((h * 60.0).round() as i64).clamp(1, i64::from(u32::MAX)) as u32,
        _ => unit_day_min.max(1),
    }
}

/// The local clock of a site. Falls back to longitude 0 if the longitude is not usable.
pub fn site_clock(epoch: Instant, day_min: u32, lon_deg: f64) -> DayClock {
    let lon = if lon_deg.is_finite() { lon_deg } else { 0.0 };
    let solar_day = Span::minutes(i64::from(day_min.max(1)));
    match DayClock::new(epoch, solar_day, lon) {
        Ok(c) => c,
        Err(_) => DayClock { epoch, solar_day, lon_deg: 0.0 },
    }
}

/// Local time at a site.
pub fn local(clock: &DayClock, at: Instant) -> LocalTime {
    clock.local(at)
}

/// Week offset of a world (w1 3.1 `week_of`), shared with we-mind's calendar.
pub fn week_calendar(seed: WorldSeed) -> we_mind::person::work::WeekCalendar {
    we_mind::person::work::WeekCalendar::of_seed(seed)
}

/// Shift moved earlier by the commute (w1 3.14, test 28). `shift` is in standard minutes
/// (1440 per day), `road` in local minutes.
pub fn shift_with_road(shift: Option<(u16, u16)>, road: u32, day_minutes: u32) -> Option<(u16, u16)> {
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

    #[test]
    fn commute_moves_shift_start() {
        assert_eq!(shift_with_road(Some((540, 1020)), 0, 1440), Some((540, 1020)));
        assert_eq!(shift_with_road(None, 30, 1440), None);
        assert_eq!(shift_with_road(Some((540, 1020)), 45, 1440), Some((495, 1020)));
        assert_eq!(shift_with_road(Some((540, 1020)), 60, 2880), Some((510, 1020)));
        assert_eq!(shift_with_road(Some((10, 480)), 30, 1440), Some((1420, 480)));
        assert_eq!(shift_with_road(Some((540, 1020)), 1440, 1440), Some((540, 1020)));
        assert_eq!(shift_with_road(Some((0, 1400)), 100, 1440), Some((0, 1400)));
    }

    #[test]
    fn day_length_rules() {
        // The unit day counts only where the sun gives no day.
        for unit in [1440, 600] {
            assert_eq!(day_minutes(None, false, unit), unit);
            assert_eq!(day_minutes(Some(30.0), true, unit), unit);
            assert_eq!(day_minutes(Some(f64::NAN), false, unit), unit);
            assert_eq!(day_minutes(Some(30.0), false, unit), 1800);
        }
    }

    #[test]
    fn local_time_by_longitude() {
        // w1 6.4: lon 90, 24 h day: minute 1079 -> (1439, day 0); 1080 -> (0, day 1).
        let c = site_clock(Instant::ZERO, 1440, 90.0);
        let a = c.local(Instant::at_minute(1079));
        let b = c.local(Instant::at_minute(1080));
        assert_eq!((a.minute, a.day.0), (1439, 0));
        assert_eq!((b.minute, b.day.0), (0, 1));
        let c0 = site_clock(Instant::ZERO, 1440, 0.0);
        let c180 = site_clock(Instant::ZERO, 1440, 180.0);
        for m in [0i64, 333, 7217] {
            let d = (i64::from(c180.local(Instant::at_minute(m)).minute) - i64::from(c0.local(Instant::at_minute(m)).minute)).rem_euclid(1440);
            assert_eq!(d, 720);
        }
    }
}
