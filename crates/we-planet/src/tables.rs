//! Embedded data tables of the planet model (s03 8.4): the biome thresholds of 3.18 and the
//! resource coefficients of 3.17. They are compiled in with `include_str!` and validated once at
//! start-up (first use); a broken table is a build defect caught by the crate's tests.
//!
//! s03 8.4 names the files `data/planet/biomes.ron` and `data/planet/resources.ron`. The workspace has
//! no `ron` dependency (requested in requests/we-planet.md), so the tables are JSON with the same
//! content, parsed with the existing `serde_json` dependency and `deny_unknown_fields`.

use serde::Deserialize;
use std::sync::OnceLock;

/// Biome thresholds (s03 3.18). C, mm per Julian year, m.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BiomeTable {
    #[serde(rename = "_doc")]
    pub doc: String,
    pub alpine_elev_m: f64,
    pub alpine_t_max_c: f64,
    pub tundra_t_max_c: f64,
    pub desert_p_base_mm: f64,
    pub desert_p_per_c_mm: f64,
    pub boreal_t_max_c: f64,
    pub taiga_p_min_mm: f64,
    pub temperate_t_max_c: f64,
    pub temperate_grassland_p_max_mm: f64,
    pub temperate_shrubland_p_max_mm: f64,
    pub temperate_rainforest_p_min_mm: f64,
    pub tropical_shrubland_p_max_mm: f64,
    pub savanna_p_max_mm: f64,
    pub tropical_rainforest_p_min_mm: f64,
}

/// Resource coefficients (s03 3.17).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceTable {
    #[serde(rename = "_doc")]
    pub doc: String,
    pub patch_lo: f64,
    pub patch_gain: f64,
    pub craton_min_dist: f64,
    pub arc_decay_steps: f64,
    pub orogen_decay_steps: f64,
    pub foreland_min_dist: f64,
    pub foreland_max_dist: f64,
    pub rift_max_dist: f64,
    pub lowland_min_m: f64,
    pub lowland_max_m: f64,
    pub shelf_min_m: f64,
    pub arid_pet_ratio: f64,
    pub iron_craton_base: f64,
    pub iron_bif_bonus: f64,
    pub iron_bif_min_age_gyr: f64,
    pub iron_volcanic: f64,
    pub copper_arc: f64,
    pub copper_volcanic: f64,
    pub orogen_metal: f64,
    pub coal_min_age_gyr: f64,
    pub coal_base: f64,
    pub coal_precip_gain: f64,
    pub coal_precip_ref_mm: f64,
    pub coal_rift_min_precip_mm: f64,
    pub oil_min_age_gyr: f64,
    pub oil_shelf: f64,
    pub oil_basin: f64,
    pub oil_without_photosynthesis: f64,
    pub salt_terminal: f64,
    pub salt_arid: f64,
    pub salt_base: f64,
    pub salt_noise: f64,
    pub radioactive_base: f64,
    pub radioactive_oxygen_bonus: f64,
    pub radioactive_min_o2_bar: f64,
    pub radioactive_gain: f64,
    pub radioactive_min_orogen: f64,
    pub radiogenic_ref_tw: f64,
    pub radiogenic_min: f64,
    pub radiogenic_max: f64,
    pub soil_min_t_c: f64,
    pub soil_precip_ref_mm: f64,
    pub soil_t_span_c: f64,
    pub soil_climate: f64,
    pub soil_alluvial_ref_km3y: f64,
    pub soil_alluvial_max: f64,
    pub soil_volcanic: f64,
    pub soil_flat_below_m: f64,
    pub soil_flat_span_m: f64,
    pub fresh_runoff_ref_mm: f64,
    pub fresh_runoff_max: f64,
    pub fresh_flow_ref_km3y: f64,
    pub fresh_flow_max: f64,
    pub fresh_cold_below_k: f64,
    pub fresh_cold_factor: f64,
}

/// Source text of the biome table.
pub const BIOMES_SRC: &str = include_str!("../data/biomes.json");
/// Source text of the resource table.
pub const RESOURCES_SRC: &str = include_str!("../data/resources.json");

fn finite(name: &str, vals: &[(&str, f64)]) -> Result<(), String> {
    for (k, v) in vals {
        if !v.is_finite() {
            return Err(format!("{name}.{k} is not finite"));
        }
    }
    Ok(())
}

fn ordered(what: &str, xs: &[f64]) -> Result<(), String> {
    if xs.windows(2).all(|w| w[0] < w[1]) {
        Ok(())
    } else {
        Err(format!("{what} must be strictly increasing: {xs:?}"))
    }
}

impl BiomeTable {
    /// Parse and validate a biome table.
    pub fn parse(src: &str) -> Result<BiomeTable, String> {
        let t: BiomeTable = serde_json::from_str(src).map_err(|e| e.to_string())?;
        t.check()?;
        Ok(t)
    }

    /// Ranges and ordering: the temperature bands and each precipitation ladder are increasing,
    /// precipitation thresholds are non-negative.
    pub fn check(&self) -> Result<(), String> {
        finite("biomes", &[("alpine_elev_m", self.alpine_elev_m), ("alpine_t_max_c", self.alpine_t_max_c), ("tundra_t_max_c", self.tundra_t_max_c), ("desert_p_base_mm", self.desert_p_base_mm), ("desert_p_per_c_mm", self.desert_p_per_c_mm), ("boreal_t_max_c", self.boreal_t_max_c), ("taiga_p_min_mm", self.taiga_p_min_mm), ("temperate_t_max_c", self.temperate_t_max_c), ("temperate_grassland_p_max_mm", self.temperate_grassland_p_max_mm), ("temperate_shrubland_p_max_mm", self.temperate_shrubland_p_max_mm), ("temperate_rainforest_p_min_mm", self.temperate_rainforest_p_min_mm), ("tropical_shrubland_p_max_mm", self.tropical_shrubland_p_max_mm), ("savanna_p_max_mm", self.savanna_p_max_mm), ("tropical_rainforest_p_min_mm", self.tropical_rainforest_p_min_mm)])?;
        ordered("tundra < boreal < temperate temperature", &[self.tundra_t_max_c, self.boreal_t_max_c, self.temperate_t_max_c])?;
        ordered(
            "temperate precipitation ladder",
            &[self.temperate_grassland_p_max_mm, self.temperate_shrubland_p_max_mm, self.temperate_rainforest_p_min_mm],
        )?;
        ordered("tropical precipitation ladder", &[self.tropical_shrubland_p_max_mm, self.savanna_p_max_mm, self.tropical_rainforest_p_min_mm])?;
        let p = [
            self.desert_p_base_mm,
            self.desert_p_per_c_mm,
            self.taiga_p_min_mm,
            self.temperate_grassland_p_max_mm,
            self.tropical_shrubland_p_max_mm,
        ];
        if p.iter().any(|&x| x < 0.0) {
            return Err("biome precipitation thresholds must be >= 0".into());
        }
        if self.alpine_elev_m <= 0.0 {
            return Err("alpine_elev_m must be > 0".into());
        }
        Ok(())
    }
}

impl ResourceTable {
    /// Parse and validate a resource table.
    pub fn parse(src: &str) -> Result<ResourceTable, String> {
        let t: ResourceTable = serde_json::from_str(src).map_err(|e| e.to_string())?;
        t.check()?;
        Ok(t)
    }

    /// Ranges: every gain, base and share is in 0..=5, reference scales and decay lengths are
    /// positive, distance and elevation windows are ordered.
    pub fn check(&self) -> Result<(), String> {
        finite("resources", &[("patch_lo", self.patch_lo), ("patch_gain", self.patch_gain), ("craton_min_dist", self.craton_min_dist), ("arc_decay_steps", self.arc_decay_steps), ("orogen_decay_steps", self.orogen_decay_steps), ("foreland_min_dist", self.foreland_min_dist), ("foreland_max_dist", self.foreland_max_dist), ("rift_max_dist", self.rift_max_dist), ("lowland_min_m", self.lowland_min_m), ("lowland_max_m", self.lowland_max_m), ("shelf_min_m", self.shelf_min_m), ("arid_pet_ratio", self.arid_pet_ratio), ("iron_craton_base", self.iron_craton_base), ("iron_bif_bonus", self.iron_bif_bonus), ("iron_bif_min_age_gyr", self.iron_bif_min_age_gyr), ("iron_volcanic", self.iron_volcanic), ("copper_arc", self.copper_arc), ("copper_volcanic", self.copper_volcanic), ("orogen_metal", self.orogen_metal), ("coal_min_age_gyr", self.coal_min_age_gyr), ("coal_base", self.coal_base), ("coal_precip_gain", self.coal_precip_gain), ("coal_precip_ref_mm", self.coal_precip_ref_mm), ("coal_rift_min_precip_mm", self.coal_rift_min_precip_mm), ("oil_min_age_gyr", self.oil_min_age_gyr), ("oil_shelf", self.oil_shelf), ("oil_basin", self.oil_basin), ("oil_without_photosynthesis", self.oil_without_photosynthesis), ("salt_terminal", self.salt_terminal), ("salt_arid", self.salt_arid), ("salt_base", self.salt_base), ("salt_noise", self.salt_noise), ("radioactive_base", self.radioactive_base), ("radioactive_oxygen_bonus", self.radioactive_oxygen_bonus), ("radioactive_min_o2_bar", self.radioactive_min_o2_bar), ("radioactive_gain", self.radioactive_gain), ("radioactive_min_orogen", self.radioactive_min_orogen), ("radiogenic_ref_tw", self.radiogenic_ref_tw), ("radiogenic_min", self.radiogenic_min), ("radiogenic_max", self.radiogenic_max), ("soil_min_t_c", self.soil_min_t_c), ("soil_precip_ref_mm", self.soil_precip_ref_mm), ("soil_t_span_c", self.soil_t_span_c), ("soil_climate", self.soil_climate), ("soil_alluvial_ref_km3y", self.soil_alluvial_ref_km3y), ("soil_alluvial_max", self.soil_alluvial_max), ("soil_volcanic", self.soil_volcanic), ("soil_flat_below_m", self.soil_flat_below_m), ("soil_flat_span_m", self.soil_flat_span_m), ("fresh_runoff_ref_mm", self.fresh_runoff_ref_mm), ("fresh_runoff_max", self.fresh_runoff_max), ("fresh_flow_ref_km3y", self.fresh_flow_ref_km3y), ("fresh_flow_max", self.fresh_flow_max), ("fresh_cold_below_k", self.fresh_cold_below_k), ("fresh_cold_factor", self.fresh_cold_factor)])?;
        let shares = [
            self.patch_lo,
            self.iron_craton_base,
            self.iron_bif_bonus,
            self.iron_volcanic,
            self.copper_arc,
            self.copper_volcanic,
            self.orogen_metal,
            self.coal_base,
            self.coal_precip_gain,
            self.oil_shelf,
            self.oil_basin,
            self.oil_without_photosynthesis,
            self.salt_terminal,
            self.salt_arid,
            self.salt_base,
            self.salt_noise,
            self.radioactive_base,
            self.radioactive_oxygen_bonus,
            self.radioactive_gain,
            self.radioactive_min_orogen,
            self.soil_climate,
            self.soil_alluvial_max,
            self.soil_volcanic,
            self.fresh_runoff_max,
            self.fresh_flow_max,
            self.fresh_cold_factor,
            self.patch_gain,
        ];
        if shares.iter().any(|&x| !(0.0..=5.0).contains(&x)) {
            return Err(format!("resource gains and shares must be in 0..=5: {shares:?}"));
        }
        let scales = [
            self.arc_decay_steps,
            self.orogen_decay_steps,
            self.coal_precip_ref_mm,
            self.soil_precip_ref_mm,
            self.soil_t_span_c,
            self.soil_alluvial_ref_km3y,
            self.soil_flat_span_m,
            self.fresh_runoff_ref_mm,
            self.fresh_flow_ref_km3y,
            self.radiogenic_ref_tw,
            self.arid_pet_ratio,
            self.fresh_cold_below_k,
        ];
        if scales.iter().any(|&x| x <= 0.0) {
            return Err(format!("resource scales must be > 0: {scales:?}"));
        }
        ordered("foreland window", &[self.foreland_min_dist, self.foreland_max_dist])?;
        ordered("lowland window", &[self.lowland_min_m, self.lowland_max_m])?;
        ordered("radiogenic clamp", &[self.radiogenic_min, self.radiogenic_max])?;
        if self.shelf_min_m >= 0.0 || self.craton_min_dist < 0.0 || self.rift_max_dist < 0.0 {
            return Err("shelf_min_m must be < 0, distances >= 0".into());
        }
        let ages = [self.iron_bif_min_age_gyr, self.coal_min_age_gyr, self.oil_min_age_gyr];
        if ages.iter().any(|&a| !(0.0..=14.0).contains(&a)) {
            return Err("resource age gates must be in 0..=14 Gyr".into());
        }
        Ok(())
    }
}

/// The validated biome table (parsed once).
pub fn biomes() -> &'static BiomeTable {
    static T: OnceLock<BiomeTable> = OnceLock::new();
    T.get_or_init(|| match BiomeTable::parse(BIOMES_SRC) {
        Ok(t) => t,
        // the embedded table is a compile-time constant checked by `embedded_tables_are_valid`
        Err(e) => panic!("we-planet: embedded data/biomes.json is invalid: {e}"),
    })
}

/// The validated resource table (parsed once).
pub fn resources() -> &'static ResourceTable {
    static T: OnceLock<ResourceTable> = OnceLock::new();
    T.get_or_init(|| match ResourceTable::parse(RESOURCES_SRC) {
        Ok(t) => t,
        Err(e) => panic!("we-planet: embedded data/resources.json is invalid: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_tables_are_valid() {
        let b = BiomeTable::parse(BIOMES_SRC).unwrap();
        assert_eq!(b.alpine_elev_m, 3500.0);
        assert_eq!(b.tropical_rainforest_p_min_mm, 2200.0);
        let r = ResourceTable::parse(RESOURCES_SRC).unwrap();
        assert_eq!(r.copper_arc, 1.15);
        assert_eq!(r.fresh_cold_below_k, 243.0);
        assert_eq!(biomes(), &b);
        assert_eq!(resources(), &r);
    }

    #[test]
    fn broken_tables_are_rejected() {
        // unknown field
        let extra = BIOMES_SRC.replacen("{", "{\"bogus\": 1.0,", 1);
        assert!(BiomeTable::parse(&extra).is_err());
        // a missing field
        let missing = RESOURCES_SRC.replace("  \"patch_gain\": 3.2,\n", "");
        assert!(ResourceTable::parse(&missing).is_err());
        // an inverted ladder
        let inv = BIOMES_SRC.replace("\"savanna_p_max_mm\": 1400.0", "\"savanna_p_max_mm\": 2400.0");
        assert!(BiomeTable::parse(&inv).unwrap_err().contains("tropical"));
        // an out-of-range share
        let big = RESOURCES_SRC.replace("\"copper_arc\": 1.15", "\"copper_arc\": 9.0");
        assert!(ResourceTable::parse(&big).is_err());
    }
}
