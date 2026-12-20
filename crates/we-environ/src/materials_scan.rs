//! Raw validation of the embedded materials.json (s09 3.19), shared by the build script (`build.rs` includes
//! this file by path) and the library. Only std and serde_json: no crate types.

/// Count of top-level object keys in a JSON text (depth-1 strings followed by ':').
pub fn top_level_key_count(src: &str) -> usize {
    let b = src.as_bytes();
    let (mut depth, mut i, mut n) = (0i32, 0usize, 0usize);
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                let mut j = i + 1;
                while j < b.len() && (b[j] as char).is_whitespace() {
                    j += 1;
                }
                if depth == 1 && j < b.len() && b[j] == b':' && start < i {
                    n += 1;
                }
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    n
}

fn is_slug(k: &str) -> bool {
    let mut c = k.chars();
    matches!(c.next(), Some('a'..='z')) && c.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

/// Every source mark the table may carry (s09 3.19: [P], [S]/[В], [OCR], [P-HTML], [calc]; Russian forms too).
pub const MARKS: [&str; 10] = ["[П", "[P]", "[P-HTML]", "[П-HTML]", "[В]", "[В,", "[S]", "OCR", "[расч]", "[calc]"];

/// Validate the raw table: an object of slug keys, no duplicate keys, each cell {"v": number | [lo, hi] |
/// null, "src": string}, every non-null v with a source mark. Ok((rows, wood_* rows)).
pub fn validate_raw(src: &str) -> Result<(usize, usize), String> {
    let v: serde_json::Value = serde_json::from_str(src).map_err(|e| format!("materials.json: {e}"))?;
    let obj = v.as_object().ok_or("materials.json: top level is not an object")?;
    if obj.len() != top_level_key_count(src) {
        return Err("materials.json: duplicate material keys".into());
    }
    for (mat, row) in obj {
        if !is_slug(mat) {
            return Err(format!("materials.json: bad key {mat}"));
        }
        let row = row.as_object().ok_or_else(|| format!("{mat}: row is not an object"))?;
        for (p, cell) in row {
            let c = cell.as_object().ok_or_else(|| format!("{mat}.{p}: not an object"))?;
            let src = c.get("src").and_then(|s| s.as_str()).unwrap_or("");
            let null = match c.get("v") {
                None | Some(serde_json::Value::Null) => true,
                Some(serde_json::Value::Number(_)) => false,
                Some(serde_json::Value::Array(a)) if a.len() == 2 && a.iter().all(|x| x.is_number()) => false,
                Some(_) => return Err(format!("{mat}.{p}: value is not a number, a pair or null")),
            };
            if !null && !MARKS.iter().any(|m| src.contains(m)) {
                return Err(format!("{mat}.{p}: a value without a source mark"));
            }
        }
    }
    Ok((obj.len(), obj.keys().filter(|k| k.starts_with("wood_")).count()))
}
