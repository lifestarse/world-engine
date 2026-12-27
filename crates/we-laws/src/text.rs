//! Numbers in messages: the `%g` form of the design (`2.44e+07`, `0.15`, `inf`).

/// `x` with at most `digits` significant digits, trailing zeros cut, as `%.<digits>g` of C writes it.
pub fn g(x: f64, digits: usize) -> String {
    if !x.is_finite() {
        return if x.is_nan() {
            "nan".into()
        } else if x > 0.0 {
            "inf".into()
        } else {
            "-inf".into()
        };
    }
    if x == 0.0 {
        return "0".into();
    }
    let digits = digits.max(1);
    let sci = format!("{:.*e}", digits - 1, x);
    let (mantissa, exp) = match sci.split_once('e') {
        Some((m, e)) => (m, e.parse::<i32>().unwrap_or(0)),
        None => (sci.as_str(), 0),
    };
    let cut = |s: &str| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if exp < -4 || exp >= digits as i32 {
        let sign = if exp < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", cut(mantissa), exp.abs());
    }
    let places = (digits as i32 - 1 - exp).max(0) as usize;
    cut(&format!("{x:.places$}"))
}

/// As [`g`], with a sign also for positive numbers (`+1`, `-0.5`).
pub fn signed(x: f64, digits: usize) -> String {
    let s = g(x, digits);
    if s.starts_with('-') {
        s
    } else {
        format!("+{s}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_look_as_in_the_design() {
        for (x, d, want) in [
            (2.44e7, 3, "2.44e+07"),
            (2e7, 3, "2e+07"),
            (0.15, 3, "0.15"),
            (100.0, 3, "100"),
            (999.96, 4, "1000"),
            (1234.5, 3, "1.23e+03"),
            (1.6e18, 6, "1.6e+18"),
            (0.0001, 6, "0.0001"),
            (0.00001, 6, "1e-05"),
            (-3.0, 3, "-3"),
            (0.0, 3, "0"),
            (f64::INFINITY, 3, "inf"),
        ] {
            assert_eq!(g(x, d), want);
        }
        assert_eq!(
            (signed(1.0, 3), signed(-1.0, 3)),
            ("+1".to_string(), "-1".to_string())
        );
    }
}
