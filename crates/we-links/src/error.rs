//! Errors of the link layer (w2 2.1, 3.1): a failing link is reported loudly with its point.

use crate::ids::LinkId;
use serde::{Deserialize, Serialize};

/// Lifecycle point at which a link failed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Point {
    Install,
    Daily,
    SceneStart,
    BeforeInputs,
    Perceive,
    Resolve,
    SceneEnd,
    Offer,
    Apply,
    Port,
}

/// A link failure: never swallowed, the scene fails loudly (w2 3.1).
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{link:?}.{point:?}: {cause}")]
pub struct LinkError {
    pub link: LinkId,
    pub point: Point,
    pub cause: String,
}

impl LinkError {
    pub fn new(link: LinkId, point: Point, cause: impl Into<String>) -> LinkError {
        LinkError { link, point, cause: cause.into() }
    }
}

/// Errors when building a registry: order constraints, duplicate verbs or ports.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum BuildError {
    #[error("link {0:?} registered twice")]
    DuplicateLink(LinkId),
    #[error("action {action:?} declared by {a:?} and {b:?}")]
    DuplicateAction { action: crate::ids::ActionId, a: LinkId, b: LinkId },
    #[error("port {port:?} declared by {a:?} and {b:?}")]
    DuplicatePort { port: crate::ids::PortId, a: LinkId, b: LinkId },
    #[error("order constraint broken: {before:?} must run before {after:?} ({why})")]
    Order { before: LinkId, after: LinkId, why: &'static str },
}

/// Result of one link body: the cause text is wrapped into a 'LinkError' by the registry.
pub type LinkResult<T> = Result<T, String>;
