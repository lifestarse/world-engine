//! Turns a wound into what its bearer feels: the body part, the tier and whether it bleeds.

use super::*;

/// A wound as its bearer feels it (w3 3.6.8, 8.9): its tier on the shared scale of s01 3.8 from the
/// severity and the lethality of this wound alone (the shock class belongs to the whole body), and
/// whether it bleeds. None when the wound has no tier: there is nothing to feel.
pub(super) fn wound_view(
    w: &we_body::types::Wound,
    blood_volume_l: f64,
) -> Result<Option<WoundView>, ControlError> {
    let lethality = we_body::bleeding::wound_lethality(w, blood_volume_l);
    let tier = we_contracts::body::tier_from(w.severity, lethality, 0)
        .map_err(|e| ControlError::Observation(format!("wound {:?}: {e}", w.id)))?;
    Ok(tier.map(|tier| WoundView {
        part: w.part,
        tier,
        bleeding: we_body::bleeding::bleeding_active(w),
    }))
}
