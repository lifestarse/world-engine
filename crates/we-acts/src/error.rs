//! Errors of the acts crate.

use thiserror::Error;

/// A catalogue that cannot be loaded (s11 3.1, 3.2 load-time validation).
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CatalogError {
    #[error("{table}: {what}")]
    Bad { table: String, what: String },
    #[error("class '{0}' is defined twice")]
    DuplicateClass(String),
    #[error("family '{0}' is registered twice")]
    DuplicateFamily(String),
}

impl CatalogError {
    pub fn bad(table: &str, what: impl Into<String>) -> CatalogError {
        CatalogError::Bad { table: table.to_string(), what: what.into() }
    }
}
