//! JSON helpers: wire values of engine types and the text forms the CLI and the protocol accept.
//!
//! Wire values are the serde forms of the `we-contracts` / `we-world` types (ARCHITECTURE.md
//! 10.4), written through `we_core::canon` so that maps keyed by ids or sites serialize; ids that
//! the envelope itself names (persons, sites) are given in their text form (`p_<16 hex>`,
//! `s_<cell>_<nth>`), and every reader accepts the text form, the plain number and the struct.
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::io::BufRead;
use we_core::id::{CellId, PersonId, SiteId};
use we_core::time::{Instant, Span, MINUTES_PER_YEAR, STD_DAY_MINUTES};

/// The wire value of any engine type: canonical JSON first (handles id-keyed maps), plain
/// serde_json second, a marker object last. Never panics.
pub fn val<T: Serialize + ?Sized>(t: &T) -> Value {
    match we_core::canon::to_value(t) {
        Ok(v) => v,
        Err(canon) => match serde_json::to_value(t) {
            Ok(v) => v,
            Err(e) => serde_json::json!({"unserializable": format!("{canon}; {e}")}),
        },
    }
}

/// One output line (compact) or a pretty block.
pub fn render(v: &Value, pretty: bool) -> String {
    let s = if pretty {
        serde_json::to_string_pretty(v)
    } else {
        serde_json::to_string(v)
    };
    s.unwrap_or_else(|e| {
        format!(
            "{{\"ok\":false,\"error\":{{\"code\":\"render\",\"detail\":{:?}}}}}",
            e.to_string()
        )
    })
}

/// The next line of the input. None: the input ended. `Some(Err)`: the line is not UTF-8; it is read up to its end,
/// so the caller can answer it and go on. An error is a failure of the input itself.
pub fn read_line(input: &mut dyn BufRead) -> std::io::Result<Option<Result<String, String>>> {
    let mut bytes = Vec::new();
    if input.read_until(b'\n', &mut bytes)? == 0 {
        return Ok(None);
    }
    Ok(Some(
        String::from_utf8(bytes).map_err(|e| format!("the line is not UTF-8: {e}")),
    ))
}

/// Text form of a person id.
pub fn person_text(p: PersonId) -> String {
    p.to_string()
}

/// Text form of a site id (`s_<cell>_<nth>`).
pub fn site_text(s: SiteId) -> String {
    s.to_string()
}

/// A person id from `p_<16 hex>` or a decimal number.
pub fn parse_person(s: &str) -> Result<PersonId, String> {
    let t = s.trim();
    if let Ok(p) = t.parse::<PersonId>() {
        return Ok(p);
    }
    t.parse::<u64>()
        .map(PersonId)
        .map_err(|_| format!("bad person id {t:?} (expected p_<16 hex> or a number)"))
}

/// A site id from `s_<cell>_<nth>`, `<cell>:<nth>`, `<cell>` (nth 0) or `{"cell":C,"nth":N}`.
pub fn parse_site(s: &str) -> Result<SiteId, String> {
    let t = s.trim();
    let bad = || format!("bad site id {t:?} (expected s_<cell>_<nth>)");
    if t.starts_with('{') {
        let v: Value = serde_json::from_str(t).map_err(|_| bad())?;
        return site_from_value(&v);
    }
    let body = t.strip_prefix("s_").unwrap_or(t);
    let (cell, nth) = match body.split_once(['_', ':']) {
        Some((c, n)) => (c, n),
        None => (body, "0"),
    };
    let cell: u32 = cell.parse().map_err(|_| bad())?;
    let nth: u16 = nth.parse().map_err(|_| bad())?;
    Ok(SiteId {
        cell: CellId(cell),
        nth,
    })
}

/// A site id from a JSON value: a text form or the struct.
pub fn site_from_value(v: &Value) -> Result<SiteId, String> {
    match v {
        Value::String(s) => parse_site(s),
        Value::Number(n) => n
            .as_u64()
            .and_then(|c| u32::try_from(c).ok())
            .map(|c| SiteId {
                cell: CellId(c),
                nth: 0,
            })
            .ok_or_else(|| format!("bad site id {n}")),
        Value::Object(m) => {
            let cell = m
                .get("cell")
                .and_then(Value::as_u64)
                .and_then(|c| u32::try_from(c).ok())
                .ok_or("site: cell missing")?;
            let nth = m
                .get("nth")
                .and_then(Value::as_u64)
                .and_then(|c| u16::try_from(c).ok())
                .unwrap_or(0);
            Ok(SiteId {
                cell: CellId(cell),
                nth,
            })
        }
        _ => Err(format!("bad site id {v}")),
    }
}

/// Serde reader of a site id in any accepted form.
pub fn de_site<'de, D: Deserializer<'de>>(d: D) -> Result<SiteId, D::Error> {
    let v = Value::deserialize(d)?;
    site_from_value(&v).map_err(D::Error::custom)
}

/// Serde reader of an optional site id.
pub fn de_opt_site<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SiteId>, D::Error> {
    let v = Option::<Value>::deserialize(d)?;
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(v) => site_from_value(&v).map(Some).map_err(D::Error::custom),
    }
}

/// Serde reader of a person id (text or number).
pub fn de_person<'de, D: Deserializer<'de>>(d: D) -> Result<PersonId, D::Error> {
    let v = Value::deserialize(d)?;
    match &v {
        Value::String(s) => parse_person(s).map_err(D::Error::custom),
        Value::Number(n) => n
            .as_u64()
            .map(PersonId)
            .ok_or_else(|| D::Error::custom("bad person id")),
        _ => Err(D::Error::custom("bad person id")),
    }
}

/// A latitude/longitude pair, degrees: `"lat,lon"` on the command line.
pub fn parse_lat_lon(s: &str) -> Result<(f64, f64), String> {
    let bad = || format!("bad point {s:?} (expected <lat>,<lon> in degrees)");
    let (a, b) = s.split_once(',').ok_or_else(bad)?;
    let lat: f64 = a.trim().parse().map_err(|_| bad())?;
    let lon: f64 = b.trim().parse().map_err(|_| bad())?;
    check_lat_lon(lat, lon)
}

/// Latitude in [-90, 90], longitude in [-180, 360) (wrapped to (-180, 180]).
pub fn check_lat_lon(lat: f64, lon: f64) -> Result<(f64, f64), String> {
    if !(lat.is_finite() && (-90.0..=90.0).contains(&lat)) {
        return Err(format!("latitude {lat} outside -90..90"));
    }
    if !(lon.is_finite() && (-180.0..360.0).contains(&lon)) {
        return Err(format!("longitude {lon} outside -180..360"));
    }
    let lon = if lon > 180.0 { lon - 360.0 } else { lon };
    Ok((lat, lon))
}

/// Serde reader of a point: `"lat,lon"`, `[lat, lon]` or `{"lat":..,"lon":..}`.
pub fn de_lat_lon<'de, D: Deserializer<'de>>(d: D) -> Result<(f64, f64), D::Error> {
    let v = Value::deserialize(d)?;
    let pair = match &v {
        Value::String(s) => return parse_lat_lon(s).map_err(D::Error::custom),
        Value::Array(a) if a.len() == 2 => (a[0].as_f64(), a[1].as_f64()),
        Value::Object(m) => (
            m.get("lat").and_then(Value::as_f64),
            m.get("lon").and_then(Value::as_f64),
        ),
        _ => (None, None),
    };
    match pair {
        (Some(lat), Some(lon)) => check_lat_lon(lat, lon).map_err(D::Error::custom),
        _ => Err(D::Error::custom(
            "bad point (expected \"lat,lon\" or [lat, lon])",
        )),
    }
}

/// An instant: `m<minute>`, `m<minute>+<ms>ms` (the Display form), a plain minute number, or
/// the wire form `{"minute":M,"ms":S}`.
pub fn parse_instant(s: &str) -> Result<Instant, String> {
    let t = s.trim();
    let bad = || format!("bad instant {t:?} (expected m<minute>[+<ms>ms] or a minute number)");
    if t.starts_with('{') {
        return serde_json::from_str::<Instant>(t).map_err(|e| format!("{}: {e}", bad()));
    }
    let body = t.strip_prefix('m').unwrap_or(t);
    let (minute, ms) = match body.split_once('+') {
        Some((m, rest)) => {
            let ms = rest.strip_suffix("ms").ok_or_else(bad)?;
            (m, ms.parse::<u16>().map_err(|_| bad())?)
        }
        None => (body, 0),
    };
    let minute: i64 = minute.parse().map_err(|_| bad())?;
    Instant::new(minute, ms).map_err(|e| format!("{}: {e:?}", bad()))
}

/// Standard days as a span, rounded half away from zero to whole minutes.
pub fn days_span(days: f64) -> Result<Span, String> {
    minutes_of(days, STD_DAY_MINUTES as f64, "days")
}

/// Standard years (525 600 minutes, ARCHITECTURE.md C4) as a span, rounded to whole minutes.
pub fn years_span(years: f64) -> Result<Span, String> {
    minutes_of(years, MINUTES_PER_YEAR as f64, "years")
}

fn minutes_of(n: f64, per: f64, what: &str) -> Result<Span, String> {
    if !n.is_finite() || n < 0.0 {
        return Err(format!("--{what} must be a finite number >= 0"));
    }
    let m = (n * per).round();
    // Span holds about +-2.9e8 years in milliseconds.
    if m > (i64::MAX / 60_000) as f64 {
        return Err(format!("--{what} {n} is beyond the clock range"));
    }
    Ok(Span::minutes(m as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_parse_in_every_form() {
        assert_eq!(parse_instant("m120").unwrap(), Instant::at_minute(120));
        assert_eq!(parse_instant("120").unwrap(), Instant::at_minute(120));
        assert_eq!(
            parse_instant("m5+250ms").unwrap(),
            Instant::new(5, 250).unwrap()
        );
        assert_eq!(
            parse_instant(r#"{"minute":7,"ms":3}"#).unwrap(),
            Instant::new(7, 3).unwrap()
        );
        assert!(parse_instant("m5+70000ms").is_err());
        assert!(parse_instant("soon").is_err());
        // The Display form round-trips.
        let i = Instant::new(987_654, 12).unwrap();
        assert_eq!(parse_instant(&i.to_string()).unwrap(), i);
    }

    #[test]
    fn sites_and_persons_parse_from_text_numbers_and_structs() {
        let s = SiteId {
            cell: CellId(12),
            nth: 3,
        };
        assert_eq!(parse_site(&site_text(s)).unwrap(), s);
        assert_eq!(parse_site("12:3").unwrap(), s);
        assert_eq!(parse_site(r#"{"cell":12,"nth":3}"#).unwrap(), s);
        assert_eq!(parse_site("12").unwrap().nth, 0);
        assert!(parse_site("s_x_1").is_err());
        let p = PersonId(0xabc);
        assert_eq!(parse_person(&person_text(p)).unwrap(), p);
        assert_eq!(parse_person("2748").unwrap(), p);
        assert!(parse_person("q_12").is_err());
    }

    #[test]
    fn a_line_that_is_not_utf8_does_not_end_the_input() {
        let mut input: &[u8] = b"one\n\xff\xfe\nlast";
        assert_eq!(
            read_line(&mut input).unwrap(),
            Some(Ok("one\n".to_string()))
        );
        assert!(read_line(&mut input).unwrap().unwrap().is_err());
        assert_eq!(read_line(&mut input).unwrap(), Some(Ok("last".to_string())));
        assert_eq!(read_line(&mut input).unwrap(), None);
    }

    #[test]
    fn points_are_checked_and_wrapped() {
        assert_eq!(parse_lat_lon("45, 10").unwrap(), (45.0, 10.0));
        assert_eq!(parse_lat_lon("0,270").unwrap(), (0.0, -90.0));
        assert!(parse_lat_lon("91,0").is_err());
        assert!(parse_lat_lon("10").is_err());
        assert!(parse_lat_lon("nan,0").is_err());
    }

    #[test]
    fn spans_round_to_minutes() {
        assert_eq!(days_span(1.0).unwrap(), Span::minutes(1440));
        assert_eq!(days_span(0.5).unwrap(), Span::minutes(720));
        assert_eq!(years_span(1.0).unwrap(), Span::minutes(525_600));
        assert!(days_span(-1.0).is_err());
        assert!(years_span(1e300).is_err());
    }

    #[test]
    fn values_of_id_keyed_maps_serialize() {
        let mut m = std::collections::BTreeMap::new();
        m.insert(
            SiteId {
                cell: CellId(1),
                nth: 0,
            },
            5u32,
        );
        let v = val(&m);
        assert!(v.is_object(), "{v}");
        assert_eq!(render(&serde_json::json!({"a":1}), false), r#"{"a":1}"#);
    }
}
