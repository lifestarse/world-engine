//! Validates the embedded materials table at build time (s09 3.19: "validated in a build script").
#[path = "src/materials_scan.rs"]
#[allow(dead_code)]
mod materials_scan;

/// Expected rows / wood_* rows (keep in step with materials::MATERIAL_ROWS, WOOD_SPECIES_ROWS).
const ROWS: (usize, usize) = (87, 25);

fn main() {
    println!("cargo:rerun-if-changed=data/materials.json");
    println!("cargo:rerun-if-changed=src/materials_scan.rs");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/materials.json");
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot read {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    match materials_scan::validate_raw(&src) {
        Ok(n) if n == ROWS => {}
        Ok(n) => {
            eprintln!("materials.json: {} rows / {} wood_* rows, expected {} / {}", n.0, n.1, ROWS.0, ROWS.1);
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
