//! `we laws run --seen-from`: distances on the command line, and what of all that is sent is felt there.
use crate::error::CliError;
use crate::laws::refuse;
use crate::laws_run::number_and_unit;
use serde_json::{json, Map, Value};
use we_laws::{Quantity, World};

/// Units of distance: a number in them, times the first and over the second, is metres. Both are whole, so that 30cm and 0.3m are the same bits.
const DISTANCE_UNITS: [(&str, f64, f64); 4] = [
    ("mm", 1.0, 1000.0),
    ("cm", 1.0, 100.0),
    ("m", 1.0, 1.0),
    ("km", 1000.0, 1.0),
];

/// "30m", "12.7 km" as metres. Units: mm, cm, m, km. Refused: no unit, not above 0, not finite.
pub fn distance_m(text: &str) -> Result<f64, CliError> {
    let (value, unit) = number_and_unit(text);
    let size = DISTANCE_UNITS.iter().find(|(name, _, _)| *name == unit);
    let (Some((_, times, over)), Some(value)) = (size, value) else {
        return Err(refuse(format!(
            "\"{text}\" is not a distance; write a number and mm, cm, m or km, such as 30m or 12.7km"
        )));
    };
    let metres = value * times / over;
    if metres <= 0.0 {
        return Err(refuse(format!("the distance \"{text}\" is not above 0")));
    }
    if !metres.is_finite() {
        return Err(refuse(format!("the distance \"{text}\" is too long")));
    }
    Ok(metres)
}

/// What is felt at each of these distances of all that is sent, in a world at rest at its instant ([`World::look`]).
pub(crate) fn seen_at(world: &World, far: &[f64]) -> Result<Vec<Value>, CliError> {
    let units = &world.book().units;
    let told = |all: &[(String, Quantity)]| -> Map<String, Value> {
        all.iter()
            .map(|(name, q)| {
                let one = json!({"value": q.value, "unit": units.show(&q.dim)});
                (name.clone(), one)
            })
            .collect()
    };
    let mut out = Vec::new();
    for from_m in far {
        for s in world.seen(*from_m).map_err(|e| refuse(e.to_string()))? {
            let arrives = s.sent_at_ms.zip(s.delay_ms).map(|(at, delay)| at + delay);
            out.push(json!({
                "at_ms": world.now_ms(),
                "from_m": from_m,
                "carrier": s.carrier,
                "sender": s.from,
                "law": s.law,
                "sent_at_ms": s.sent_at_ms,
                "sent": told(&s.sent),
                "delay_ms": s.delay_ms,
                "arrives_at_ms": arrives,
                "felt": told(&s.felt),
                "faint": s.faint,
                "gaps": s.gaps,
            }));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_distance_is_a_number_and_a_unit() {
        for (text, want) in [
            ("30m", 30.0),
            ("12.7km", 12_700.0),
            (" 1.5 km ", 1500.0),
            ("30cm", 0.3),
            ("300 mm", 0.3),
            ("0.3m", 0.3),
            ("1e3m", 1000.0),
        ] {
            assert_eq!(distance_m(text), Ok(want), "{text}");
        }
    }

    #[test]
    fn what_is_no_distance_is_refused() {
        for (text, reason) in [
            ("", "is not a distance"),
            (
                "30",
                "is not a distance; write a number and mm, cm, m or km",
            ),
            ("m", "is not a distance"),
            ("30 M", "is not a distance"),
            ("30 miles", "is not a distance"),
            ("3m 20cm", "is not a distance"),
            ("3m,30m", "is not a distance"),
            ("nan m", "is not a distance"),
            ("inf m", "is not a distance"),
            ("1e999m", "is not a distance"),
            ("0m", "is not above 0"),
            ("-3m", "is not above 0"),
            // So small that nothing is left of it in metres.
            ("4e-324mm", "is not above 0"),
            ("1e308km", "is too long"),
        ] {
            let e = distance_m(text).unwrap_err();
            assert_eq!(e.code, "laws");
            assert!(e.detail.contains(reason), "{text}: {}", e.detail);
        }
    }
}
