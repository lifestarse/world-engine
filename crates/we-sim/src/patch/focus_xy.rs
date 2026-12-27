use super::*;

impl PatchRun {
    /// Position of the focus body, metres (engine-side only; never part of the slice).
    pub fn focus_xy(&self) -> Option<(f64, f64)> {
        self.focus_index()
            .map(|i| (self.creatures[i].x, self.creatures[i].y))
    }

    /// Plain-data snapshot.
    pub fn dump(&self) -> PatchRun {
        self.clone()
    }

    /// BLAKE2b-128 of the canonical snapshot (s10 4.8).
    pub fn fingerprint(&self) -> SimResult<Hash128> {
        Ok(canon::hash128(
            &canon::to_canon_bytes(self).map_err(|e| SimError::Snapshot(e.to_string()))?,
        ))
    }
}
