//! Read-only queries to the real-name bank: cultures, their naming conventions and family names.

use super::*;

impl NameService {
    pub fn culture_for(&self, world: WorldSeed, lang_index: u32) -> Option<CultureCode> {
        self.bank.as_ref()?.culture_for(world, lang_index)
    }

    pub fn culture_of_name(&self, name: &str) -> Option<CultureCode> {
        self.bank.as_ref()?.culture_of_name(name)
    }

    pub fn convention(&self, c: &CultureCode) -> Option<&NamingConvention> {
        self.bank.as_ref()?.convention(c)
    }

    /// Family name (base form) of a lineage key in a bank culture.
    pub fn family_name(
        &self,
        world: WorldSeed,
        c: &CultureCode,
        key: &str,
    ) -> Result<String, NameError> {
        Ok(self
            .bank
            .as_ref()
            .ok_or(NameError::BankMissing)?
            .family(world, c, key)?
            .display)
    }

    pub fn family_of(&self, full: &str, c: &CultureCode) -> Option<String> {
        self.bank.as_ref()?.family_of(full, c)
    }

    /// Whether a wife keeps her surname in a bank culture.
    pub fn wife_keeps(&self, c: &CultureCode) -> bool {
        self.convention(c).is_some_and(|v| v.wife_keeps_surname)
    }

    pub fn cultures(&self) -> &[CultureCode] {
        self.bank.as_ref().map(|b| b.cultures()).unwrap_or(&[])
    }
}
