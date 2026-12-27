//! Text into tokens.
use super::code::CmpOp;
use crate::error::Result;

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Num(f64),
    /// A number, white space and a unit of whole exponents: `5 kg m^-3` (`QTY` of kernel.py).
    Qty(f64, String),
    /// A name with its dots, no white space inside.
    Name(String),
    And,
    Or,
    /// One of `+ - * / ^ ( ) , =`.
    Sign(char),
    Cmp(CmpOp),
}

/// Splits `text` into tokens, each with the place (in characters, from 1) where it starts.
///
/// * Numbers: `5`, `5.`, `.5`, `2.6e6`, `1e-3`. A number that is not finite is refused.
/// * After a number and at least one blank, letters are a unit: one or more names, each with `^` and a whole
///   number if wanted (`QTY` of kernel.py, line of `QTY=re.compile`). `and`, `or` and `if` end it. The `^` after
///   a unit belongs to the unit. A name glued to a number (`5kg`) is refused.
/// * A name is `[A-Za-z_][A-Za-z0-9_]*` and any number of `.` followed by the same. A dot at its end is refused.
/// * `**`, `==`, `!=`, `%`, `[`, quotes and every other sign are refused: `cannot read "<text>" (near place n)`.
///   For `==` the text is `compare with one of < <= > >= ; for "is the same" use same(a,b)`.
/// * A text of more than 20,000 characters is refused.
pub fn lex(text: &str) -> Result<Vec<(usize, Token)>> {
    todo!("task expr: {text}")
}
