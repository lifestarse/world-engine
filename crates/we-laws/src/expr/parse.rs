//! Tokens into a tree.
use super::ast::{BinOp, Node};
use super::lex::{lex, unread, Token};
use crate::error::{LawsError, Result};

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
    let mut p = Parser {
        text,
        tokens: lex(text)?,
        at: 0,
        depth: 0,
        nodes: 0,
    };
    let node = p.any()?;
    match p.peek() {
        None => Ok(node),
        Some(_) => Err(p.bad()),
    }
}

/// Plain and named inputs of a call.
type Inputs = (Vec<Node>, Vec<(String, Node)>);

struct Parser<'a> {
    text: &'a str,
    tokens: Vec<(usize, Token)>,
    at: usize,
    depth: usize,
    nodes: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at).map(|(_, t)| t)
    }
    /// The refusal of the token that is next, or of the end of the text.
    fn bad(&self) -> LawsError {
        let place = match self.tokens.get(self.at) {
            Some((place, _)) => *place,
            None => self.text.chars().count() + 1,
        };
        unread(self.text, place)
    }
    /// Takes the next token if it is this sign.
    fn eat(&mut self, sign: char) -> bool {
        let there = matches!(self.peek(), Some(Token::Sign(c)) if *c == sign);
        if there {
            self.at += 1;
        }
        there
    }
    fn need(&mut self, sign: char) -> Result<()> {
        if self.eat(sign) {
            Ok(())
        } else {
            Err(self.bad())
        }
    }
    /// Counts a node of the tree.
    fn made(&mut self, node: Node) -> Result<Node> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.bad());
        }
        Ok(node)
    }
    /// Reads something one level deeper.
    fn deeper(&mut self, read: fn(&mut Self) -> Result<Node>) -> Result<Node> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.bad());
        }
        let node = read(self)?;
        self.depth -= 1;
        Ok(node)
    }

    fn any(&mut self) -> Result<Node> {
        let first = self.all()?;
        if !matches!(self.peek(), Some(Token::Or)) {
            return Ok(first);
        }
        let mut parts = vec![first];
        while matches!(self.peek(), Some(Token::Or)) {
            self.at += 1;
            parts.push(self.all()?);
        }
        self.made(Node::Or(parts))
    }

    fn all(&mut self) -> Result<Node> {
        let first = self.comparison()?;
        if !matches!(self.peek(), Some(Token::And)) {
            return Ok(first);
        }
        let mut parts = vec![first];
        while matches!(self.peek(), Some(Token::And)) {
            self.at += 1;
            parts.push(self.comparison()?);
        }
        self.made(Node::And(parts))
    }

    fn comparison(&mut self) -> Result<Node> {
        let left = self.sum()?;
        let op = match self.peek() {
            Some(Token::Cmp(op)) => *op,
            _ => return Ok(left),
        };
        self.at += 1;
        let right = self.sum()?;
        if matches!(self.peek(), Some(Token::Cmp(_))) {
            return Err(self.bad());
        }
        self.made(Node::Cmp(op, Box::new(left), Box::new(right)))
    }

    fn sum(&mut self) -> Result<Node> {
        let mut left = self.product()?;
        loop {
            let op = match self.peek() {
                Some(Token::Sign('+')) => BinOp::Add,
                Some(Token::Sign('-')) => BinOp::Sub,
                _ => return Ok(left),
            };
            self.at += 1;
            let right = self.product()?;
            left = self.made(Node::Bin(op, Box::new(left), Box::new(right)))?;
        }
    }

    fn product(&mut self) -> Result<Node> {
        let mut left = self.signed()?;
        loop {
            let op = match self.peek() {
                Some(Token::Sign('*')) => BinOp::Mul,
                Some(Token::Sign('/')) => BinOp::Div,
                _ => return Ok(left),
            };
            self.at += 1;
            let right = self.signed()?;
            left = self.made(Node::Bin(op, Box::new(left), Box::new(right)))?;
        }
    }

    fn signed(&mut self) -> Result<Node> {
        if self.eat('-') {
            let inner = self.deeper(Self::signed)?;
            return self.made(Node::Neg(Box::new(inner)));
        }
        if self.eat('+') {
            return self.deeper(Self::signed);
        }
        self.power()
    }

    fn power(&mut self) -> Result<Node> {
        let base = self.atom()?;
        if !self.eat('^') {
            return Ok(base);
        }
        let exponent = self.deeper(Self::signed)?;
        self.made(Node::Bin(BinOp::Pow, Box::new(base), Box::new(exponent)))
    }

    fn atom(&mut self) -> Result<Node> {
        let node = match self.peek() {
            Some(Token::Num(x)) => Node::Num(*x),
            Some(Token::Qty(value, unit)) => Node::Qty {
                value: *value,
                unit: unit.clone(),
            },
            Some(Token::Name(name)) => {
                let name = name.clone();
                return self.named(name);
            }
            Some(Token::Sign('(')) => {
                self.at += 1;
                let inner = self.deeper(Self::any)?;
                self.need(')')?;
                return Ok(inner);
            }
            _ => return Err(self.bad()),
        };
        self.at += 1;
        self.made(node)
    }

    /// A name, `pi`, `if(...)` or a call; the name is the next token.
    fn named(&mut self, name: String) -> Result<Node> {
        self.at += 1;
        if !self.eat('(') {
            return match name.as_str() {
                "if" => Err(self.bad()),
                "pi" => self.made(Node::Num(std::f64::consts::PI)),
                _ => self.made(Node::Name(name)),
            };
        }
        let (plain, named) = self.inputs(&name)?;
        if name != "if" {
            return self.made(Node::Call { name, plain, named });
        }
        match <[Node; 3]>::try_from(plain) {
            Ok(three) if named.is_empty() => self.made(Node::If(Box::new(three))),
            _ => Err(LawsError::why("if(a<b, x, y) expected")),
        }
    }

    /// The inputs of a call up to its closing bracket: all plain or all named.
    fn inputs(&mut self, of: &str) -> Result<Inputs> {
        let mut plain: Vec<Node> = Vec::new();
        let mut named: Vec<(String, Node)> = Vec::new();
        if self.eat(')') {
            return Ok((plain, named));
        }
        loop {
            match self.input_name() {
                Some(name) if plain.is_empty() => {
                    if named.iter().any(|(n, _)| *n == name) {
                        return Err(LawsError::why(format!("{of}: {name} is given twice")));
                    }
                    self.at += 2;
                    named.push((name, self.deeper(Self::any)?));
                }
                None if named.is_empty() => plain.push(self.deeper(Self::any)?),
                _ => return Err(self.bad()),
            }
            if self.eat(')') {
                return Ok((plain, named));
            }
            self.need(',')?;
        }
    }

    /// The name in `name=`, if that is what comes next.
    fn input_name(&self) -> Option<String> {
        match (self.peek(), self.tokens.get(self.at + 1)) {
            (Some(Token::Name(name)), Some((_, Token::Sign('=')))) => Some(name.clone()),
            _ => None,
        }
    }
}
