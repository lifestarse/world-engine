//! Tests on kinds, written as data (`checks` of a book).
use super::Kind;
use crate::error::Result;
use crate::expr::Expr;
use crate::formula::Library;
use crate::quantity::Quantity;
use crate::unit::Units;
use serde_json::Value;
use std::collections::BTreeMap;

/// One test: for each kind it fits, `needs` must hold where `when` holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Plausible {
    pub id: String,
    /// The test concerns kinds in kg that consist of nothing else than these.
    pub shares: Vec<String>,
    pub num: BTreeMap<String, Quantity>,
    /// In an order in which each uses only what stands before it ([`super::law::in_order`]).
    pub lets: Vec<(String, Expr)>,
    pub when: Expr,
    pub needs: Expr,
    /// The reason, with `%(name)s` for the value of a `let`, written with 3 digits.
    pub says: String,
}

impl Plausible {
    /// Keys: id on shares num let when needs says. `on` must be `kind`. A `%(name)s` in `says` that names no `let` is
    /// refused, and so is any other `%`.
    pub fn read(units: &Units, v: &Value) -> Result<Plausible> {
        todo!("task book: {units:?} {v}")
    }

    /// Tests one kind (the loop over `checks` in `World.__init__`). The names are `k.<share>` (0 if the kind has none), `k.h`,
    /// `k.c_p` (per kg), the numbers and the lets. A failed test is refused as `<kind>: <says>`, for example
    /// `its h gives 2.44e+07 J/kg when burned, its elements allow about 2e+07`. A value outside the range of a
    /// formula tells nothing: it is returned as a note, not as a fault.
    pub fn test(&self, units: &Units, lib: &Library, kind: &Kind) -> Result<Option<String>> {
        todo!("task book: {units:?} {} {}", lib.len(), kind.id)
    }
}
