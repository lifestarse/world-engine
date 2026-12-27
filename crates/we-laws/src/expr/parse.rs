//! Tokens into a tree.
use super::ast::Node;
use crate::error::Result;

/// Most nested brackets and signs; most nodes of one tree. Both protect the stack from a runaway text.
pub const MAX_DEPTH: usize = 100;
pub const MAX_NODES: usize = 5000;

/// Reads one expression (`parse` of lang.py and kernel.py). Binding, loosest first: `or`, `and`, one
/// comparison (`a<b<c` is refused), `+ -`, `* /`, sign, `^` (to the right; `-a^2` is `-(a^2)`, `2^-1` is read).
///
/// * `if(cond,x,y)` gives [`Node::If`]; another number of inputs is refused: `if(a<b, x, y) expected`.
/// * `pi` gives [`Node::Num`]. `name(...)` gives [`Node::Call`]; inputs are all plain or all named; the
///   same input named twice is refused. A call without inputs is allowed here.
/// * An empty text, something left over at the end, or a limit passed is refused with the text and the place:
///   `cannot read "<text>" (near place n)`.
pub fn parse(text: &str) -> Result<Node> {
    todo!("task expr: {text}")
}
