//! Text into tokens.
use super::code::CmpOp;
use crate::error::{LawsError, Result};

/// Most characters of one text.
const MAX_TEXT: usize = 20_000;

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
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > MAX_TEXT {
        return Err(LawsError::why(format!(
            "is too long: {} characters, at most {MAX_TEXT}",
            chars.len()
        )));
    }
    let mut lexer = Lexer { text, chars, at: 0 };
    let mut out = Vec::new();
    loop {
        lexer.blanks();
        let place = lexer.at + 1;
        match lexer.peek() {
            None => return Ok(out),
            Some(c) => out.push((place, lexer.token(c)?)),
        }
    }
}

/// The refusal of a text that is no expression; `place` counts characters from 1.
pub(super) fn unread(text: &str, place: usize) -> LawsError {
    LawsError::why(format!("cannot read \"{text}\" (near place {place})"))
}

fn starts_name(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn in_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

struct Lexer<'a> {
    text: &'a str,
    chars: Vec<char>,
    at: usize,
}

impl Lexer<'_> {
    fn peek(&self) -> Option<char> {
        self.ahead(0)
    }
    fn ahead(&self, n: usize) -> Option<char> {
        self.chars.get(self.at + n).copied()
    }
    /// Is the character `n` places ahead there, and is it one of these?
    fn is(&self, n: usize, f: impl Fn(char) -> bool) -> bool {
        self.ahead(n).is_some_and(f)
    }
    fn skip_while(&mut self, f: impl Fn(char) -> bool) {
        while self.is(0, &f) {
            self.at += 1;
        }
    }
    fn blanks(&mut self) {
        self.skip_while(char::is_whitespace);
    }
    fn since(&self, start: usize) -> String {
        self.chars
            .iter()
            .skip(start)
            .take(self.at - start)
            .collect()
    }
    /// The refusal of the character that is next.
    fn bad(&self) -> LawsError {
        unread(self.text, self.at + 1)
    }

    fn token(&mut self, c: char) -> Result<Token> {
        if c.is_ascii_digit() || (c == '.' && self.is(1, |d| d.is_ascii_digit())) {
            return self.number();
        }
        if starts_name(c) {
            let name = self.name()?;
            return Ok(match name.as_str() {
                "and" => Token::And,
                "or" => Token::Or,
                _ => Token::Name(name),
            });
        }
        let equal_next = self.is(1, |d| d == '=');
        let (token, len) = match c {
            '<' if equal_next => (Token::Cmp(CmpOp::Le), 2),
            '>' if equal_next => (Token::Cmp(CmpOp::Ge), 2),
            '<' => (Token::Cmp(CmpOp::Lt), 1),
            '>' => (Token::Cmp(CmpOp::Gt), 1),
            '=' if equal_next => {
                return Err(LawsError::why(
                    "compare with one of < <= > >= ; for \"is the same\" use same(a,b)",
                ))
            }
            '*' if self.is(1, |d| d == '*') => return Err(self.bad()),
            '+' | '-' | '*' | '/' | '^' | '(' | ')' | ',' | '=' => (Token::Sign(c), 1),
            _ => return Err(self.bad()),
        };
        self.at += len;
        Ok(token)
    }

    /// A name with its dots; the next character starts it.
    fn name(&mut self) -> Result<String> {
        let start = self.at;
        loop {
            if !self.is(0, starts_name) {
                return Err(self.bad());
            }
            self.skip_while(in_name);
            if !self.is(0, |c| c == '.') {
                return Ok(self.since(start));
            }
            self.at += 1;
        }
    }

    fn number(&mut self) -> Result<Token> {
        let start = self.at;
        self.skip_while(|c| c.is_ascii_digit());
        if self.is(0, |c| c == '.') {
            self.at += 1;
            self.skip_while(|c| c.is_ascii_digit());
        }
        if self.is(0, |c| c == 'e' || c == 'E') {
            let sign = usize::from(self.is(1, |c| c == '+' || c == '-'));
            if self.is(1 + sign, |c| c.is_ascii_digit()) {
                self.at += 1 + sign;
                self.skip_while(|c| c.is_ascii_digit());
            }
        }
        if self.is(0, |c| in_name(c) || c == '.') {
            return Err(self.bad());
        }
        let value = match self.since(start).parse::<f64>() {
            Ok(x) if x.is_finite() => x,
            _ => return Err(unread(self.text, start + 1)),
        };
        let unit = self.unit()?;
        Ok(if unit.is_empty() {
            Token::Num(value)
        } else {
            Token::Qty(value, unit)
        })
    }

    /// The unit after a number, its names joined by one blank; empty if there is none.
    fn unit(&mut self) -> Result<String> {
        let mut unit = String::new();
        loop {
            let before = self.at;
            self.blanks();
            if self.at == before || !self.is(0, |c| c.is_ascii_alphabetic()) {
                // A power sign that stands apart could mean the unit or the whole quantity.
                if !unit.is_empty() && self.is(0, |c| c == '^') {
                    return Err(self.bad());
                }
                return Ok(unit);
            }
            let start = self.at;
            let name = self.name()?;
            if matches!(name.as_str(), "and" | "or" | "if") {
                self.at = before;
                return Ok(unit);
            }
            if self.is(0, |c| c == '^') {
                self.at += 1;
                if self.is(0, |c| c == '-') {
                    self.at += 1;
                }
                if !self.is(0, |c| c.is_ascii_digit()) {
                    return Err(self.bad());
                }
                self.skip_while(|c| c.is_ascii_digit());
                if self.is(0, |c| in_name(c) || c == '.') {
                    return Err(self.bad());
                }
            }
            if !unit.is_empty() {
                unit.push(' ');
            }
            unit.push_str(&self.since(start));
        }
    }
}
