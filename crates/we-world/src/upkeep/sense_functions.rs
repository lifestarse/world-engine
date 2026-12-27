use super::*;

/// The functions of eyes, ears and head left by the wounds (w3 3.6.3 `part_functions`); wounds
/// that do not fit the schema are skipped.
pub(in super::super) fn sense_functions(
    wounds: &[we_body::types::Wound],
) -> we_contracts::perception::SensesPartFunctions {
    let fit: Vec<we_body::types::Wound> =
        wounds.iter().filter(|w| w.fits_schema()).cloned().collect();
    let f = we_body::injury::part_functions(&fit);
    we_contracts::perception::SensesPartFunctions {
        eyes: Some(f.eyes),
        ears: Some(f.ears),
        head: Some(f.head),
        ..Default::default()
    }
}
