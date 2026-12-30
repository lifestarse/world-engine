//! The formula language (lang.py, check.py and `World.tr` of kernel.py, with the additions of design.md).
//!
//! `+ - * / ^`, brackets, numbers, `pi`, numbers with a whole-exponent unit (`5 kg m^-3`), names with dots,
//! comparisons `< <= > >=`, `and`, `or`, `if(cond, x, y)`, the functions of [`code::Fn1`], `min`, `max`,
//! `atan2`, and calls of formulas with named inputs (`x.y(A=..., b=...)`).
//!
//! Text -> [`ast::Node`] ([`parse`]) -> [`code::Code`] ([`compile`], units checked once) -> a value
//! ([`run`]): one interpreter, over plain numbers or over lines with an error band ([`line`]).

pub mod ast;
pub mod code;
pub mod compile;
pub mod known;
pub mod lex;
pub mod line;
pub mod parse;
pub mod run;
mod shared;

pub use ast::{Expr, Node};
pub use code::Code;
pub use compile::{compile, Named, Scope, Ty};
pub use run::{run, Env, NoEnv, Stop};
