//! The tree of an expression.
use super::code::CmpOp;
use crate::error::Result;
use std::collections::BTreeSet;

/// An expression with the text it was written as; the text stands in messages.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub text: String,
    pub node: Node,
}

impl Expr {
    pub fn parse(text: &str) -> Result<Expr> {
        Ok(Expr {
            text: text.to_string(),
            node: super::parse::parse(text)?,
        })
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A number without a unit; `pi` is one too.
    Num(f64),
    /// A number that carries its unit: `5 kg`.
    Qty {
        value: f64,
        unit: String,
    },
    /// A name, with all its dots: `a.gets.wave.over`.
    Name(String),
    Neg(Box<Node>),
    Bin(BinOp, Box<Node>, Box<Node>),
    Cmp(CmpOp, Box<Node>, Box<Node>),
    And(Vec<Node>),
    Or(Vec<Node>),
    /// Condition, value if true, value if false.
    If(Box<[Node; 3]>),
    /// A function (`plain` inputs) or a formula (`named` inputs).
    Call {
        name: String,
        plain: Vec<Node>,
        named: Vec<(String, Node)>,
    },
}

impl Node {
    /// The nodes directly below this one.
    pub fn parts(&self) -> Vec<&Node> {
        match self {
            Node::Num(_) | Node::Qty { .. } | Node::Name(_) => Vec::new(),
            Node::Neg(a) => vec![a],
            Node::Bin(_, a, b) | Node::Cmp(_, a, b) => vec![a, b],
            Node::And(v) | Node::Or(v) => v.iter().collect(),
            Node::If(v) => v.iter().collect(),
            Node::Call { plain, named, .. } => {
                plain.iter().chain(named.iter().map(|(_, n)| n)).collect()
            }
        }
    }

    /// Every name that is read, functions and formulas not included.
    pub fn names(&self) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        let mut todo = vec![self];
        while let Some(n) = todo.pop() {
            if let Node::Name(s) = n {
                out.insert(s.as_str());
            }
            todo.extend(n.parts());
        }
        out
    }

    /// The parts of an open sum: `a-b+c` has three. Anything else is one part (the look for a drive and a
    /// brake in one push, `World.__init__`).
    pub fn terms(&self) -> Vec<&Node> {
        let mut out = Vec::new();
        let mut todo = vec![self];
        while let Some(n) = todo.pop() {
            match n {
                Node::Bin(BinOp::Add | BinOp::Sub, a, b) => todo.extend([&**b, &**a]),
                other => out.push(other),
            }
        }
        out
    }
}
