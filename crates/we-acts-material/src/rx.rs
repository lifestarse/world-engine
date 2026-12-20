//! [NEW] A tiny backtracking regular-expression matcher for the O*NET DWA tagging rules
//! (data/onet/dwa_rules.tsv). Only the subset the rules use: literals, `.`, classes `[...]`, `\\b`,
//! `\\w` `\\d` `\\s` (and negations), anchors `^` `$`, groups `(...)` `(?:...)`, look-ahead `(?=...)`
//! `(?!...)`, alternation and the quantifiers `* + ? {m} {m,} {m,n}` (a trailing lazy `?` is accepted;
//! it cannot change whether a search matches). Semantics follow Python `re.search` for these
//! patterns (word characters are Unicode alphanumerics and `_`). The workspace has no regex crate
//! dependency, so this is local (requests/we-acts-material.md 7).

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Lit(char),
    Any,
    Class { items: Vec<ClassItem>, neg: bool },
    WordB,
    NotWordB,
    Start,
    End,
    Group(Vec<Vec<Node>>),
    Look { neg: bool, alts: Vec<Vec<Node>> },
    Rep { node: Box<Node>, min: u32, max: u32 },
}

#[derive(Clone, Debug, PartialEq)]
enum ClassItem {
    Ch(char),
    Range(char, char),
    Word(bool),
    Digit(bool),
    Space(bool),
}

impl ClassItem {
    fn hit(&self, c: char) -> bool {
        match *self {
            ClassItem::Ch(x) => c == x,
            ClassItem::Range(a, b) => a <= c && c <= b,
            ClassItem::Word(pos) => is_word(c) == pos,
            ClassItem::Digit(pos) => c.is_numeric() == pos,
            ClassItem::Space(pos) => c.is_whitespace() == pos,
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A compiled pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct Rx {
    src: String,
    alts: Vec<Vec<Node>>,
}

impl Rx {
    /// Compile; Err names the problem and its char offset.
    pub fn new(src: &str) -> Result<Rx, String> {
        let chars: Vec<char> = src.chars().collect();
        let mut p = Parser { c: &chars, i: 0 };
        let alts = p.alts()?;
        if p.i != chars.len() {
            return Err(format!("unbalanced ')' at {} in {src:?}", p.i));
        }
        Ok(Rx { src: src.to_string(), alts })
    }
    pub fn as_str(&self) -> &str {
        &self.src
    }
    /// Python re.search: true if the pattern matches anywhere in the text.
    pub fn search(&self, text: &str) -> bool {
        let t: Vec<char> = text.chars().collect();
        (0..=t.len()).any(|i| self.alts.iter().any(|s| seq(s, i, &t, &mut |_| true)))
    }
}

struct Parser<'a> {
    c: &'a [char],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.c.get(self.i).copied()
    }
    fn alts(&mut self) -> Result<Vec<Vec<Node>>, String> {
        let mut alts = vec![self.seq()?];
        while self.peek() == Some('|') {
            self.i += 1;
            alts.push(self.seq()?);
        }
        Ok(alts)
    }
    fn seq(&mut self) -> Result<Vec<Node>, String> {
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom()?;
            let atom = self.quant(atom)?;
            out.push(atom);
        }
        Ok(out)
    }
    fn quant(&mut self, atom: Node) -> Result<Node, String> {
        let (min, max) = match self.peek() {
            Some('*') => (0, u32::MAX),
            Some('+') => (1, u32::MAX),
            Some('?') => (0, 1),
            Some('{') => {
                let close = self.c[self.i..].iter().position(|&x| x == '}').ok_or("unclosed {")? + self.i;
                let body: String = self.c[self.i + 1..close].iter().collect();
                let (a, b) = match body.split_once(',') {
                    Some((a, b)) => (a.trim().parse::<u32>().map_err(|e| e.to_string())?, if b.trim().is_empty() { u32::MAX } else { b.trim().parse::<u32>().map_err(|e| e.to_string())? }),
                    None => {
                        let n = body.trim().parse::<u32>().map_err(|e| e.to_string())?;
                        (n, n)
                    }
                };
                self.i = close;
                (a, b)
            }
            _ => return Ok(atom),
        };
        self.i += 1;
        if self.peek() == Some('?') {
            self.i += 1; // lazy: same existence semantics
        }
        if matches!(atom, Node::Start | Node::End | Node::WordB | Node::NotWordB) {
            return Err(format!("quantified anchor at {}", self.i));
        }
        Ok(Node::Rep { node: Box::new(atom), min, max })
    }
    fn atom(&mut self) -> Result<Node, String> {
        let c = self.peek().ok_or("unexpected end")?;
        self.i += 1;
        Ok(match c {
            '.' => Node::Any,
            '^' => Node::Start,
            '$' => Node::End,
            '(' => {
                let mut look = None;
                if self.peek() == Some('?') {
                    match self.c.get(self.i + 1) {
                        Some(':') => {}
                        Some('!') => look = Some(true),
                        Some('=') => look = Some(false),
                        other => return Err(format!("unsupported group (?{other:?}")),
                    }
                    self.i += 2;
                }
                let alts = self.alts()?;
                if self.peek() != Some(')') {
                    return Err("unclosed (".into());
                }
                self.i += 1;
                match look {
                    Some(neg) => Node::Look { neg, alts },
                    None => Node::Group(alts),
                }
            }
            '[' => self.class()?,
            '\\' => {
                let e = self.peek().ok_or("trailing backslash")?;
                self.i += 1;
                match e {
                    'b' => Node::WordB,
                    'B' => Node::NotWordB,
                    'w' | 'W' | 'd' | 'D' | 's' | 'S' => Node::Class { items: vec![esc_class(e)], neg: false },
                    'n' => Node::Lit('\n'),
                    't' => Node::Lit('\t'),
                    other => Node::Lit(other),
                }
            }
            '*' | '+' | '?' => return Err(format!("nothing to repeat at {}", self.i - 1)),
            other => Node::Lit(other),
        })
    }
    fn class(&mut self) -> Result<Node, String> {
        let mut neg = false;
        if self.peek() == Some('^') {
            neg = true;
            self.i += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let c = self.peek().ok_or("unclosed [")?;
            self.i += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            let lo = if c == '\\' {
                let e = self.peek().ok_or("trailing backslash")?;
                self.i += 1;
                if "wWdDsS".contains(e) {
                    items.push(esc_class(e));
                    continue;
                }
                match e {
                    'n' => '\n',
                    't' => '\t',
                    o => o,
                }
            } else {
                c
            };
            if self.peek() == Some('-') && self.c.get(self.i + 1).is_some_and(|&x| x != ']') {
                let hi = self.c[self.i + 1];
                self.i += 2;
                items.push(ClassItem::Range(lo, hi));
            } else {
                items.push(ClassItem::Ch(lo));
            }
        }
        Ok(Node::Class { items, neg })
    }
}

fn esc_class(e: char) -> ClassItem {
    match e {
        'w' => ClassItem::Word(true),
        'W' => ClassItem::Word(false),
        'd' => ClassItem::Digit(true),
        'D' => ClassItem::Digit(false),
        's' => ClassItem::Space(true),
        _ => ClassItem::Space(false),
    }
}

fn seq(nodes: &[Node], i: usize, t: &[char], k: &mut dyn FnMut(usize) -> bool) -> bool {
    match nodes.split_first() {
        None => k(i),
        Some((n, rest)) => node(n, i, t, &mut |j| seq(rest, j, t, k)),
    }
}

fn boundary(i: usize, t: &[char]) -> bool {
    let before = i > 0 && is_word(t[i - 1]);
    let after = i < t.len() && is_word(t[i]);
    before != after
}

fn node(n: &Node, i: usize, t: &[char], k: &mut dyn FnMut(usize) -> bool) -> bool {
    match n {
        Node::Lit(c) => i < t.len() && t[i] == *c && k(i + 1),
        Node::Any => i < t.len() && t[i] != '\n' && k(i + 1),
        Node::Class { items, neg } => i < t.len() && items.iter().any(|it| it.hit(t[i])) != *neg && k(i + 1),
        Node::WordB => boundary(i, t) && k(i),
        Node::NotWordB => !boundary(i, t) && k(i),
        Node::Start => i == 0 && k(i),
        Node::End => i == t.len() && k(i),
        Node::Group(alts) => {
            for s in alts {
                if seq(s, i, t, k) {
                    return true;
                }
            }
            false
        }
        Node::Look { neg, alts } => {
            let found = alts.iter().any(|s| seq(s, i, t, &mut |_| true));
            found != *neg && k(i)
        }
        Node::Rep { node: inner, min, max } => rep(inner, *min, *max, 0, i, t, k),
    }
}

fn rep(inner: &Node, min: u32, max: u32, count: u32, i: usize, t: &[char], k: &mut dyn FnMut(usize) -> bool) -> bool {
    if count < max && node(inner, i, t, &mut |j| j != i && rep(inner, min, max, count + 1, j, t, k)) {
        return true;
    }
    count >= min && k(i)
}

#[cfg(test)]
mod tests {
    use super::Rx;

    fn s(p: &str, t: &str) -> bool {
        Rx::new(p).unwrap().search(t)
    }

    #[test]
    fn python_search_semantics() {
        assert!(s(r"\b(blast|explosive|detonat)", "use explosives to break rock"));
        assert!(!s(r"\bblast", "sandblasting"));
        assert!(s(r"^(direct|manage)\b", "direct staff"));
        assert!(!s(r"^(direct|manage)\b", "redirect staff"));
        assert!(!s(r"^(direct|manage)\b", "directly"));
        assert!(s(r"support.*(mine|tunnel)", "install supports in tunnels"));
        assert!(s(r"\bcapture\b(?!.*\b(animal|image))", "capture fugitives"));
        assert!(!s(r"\bcapture\b(?!.*\b(animal|image))", "capture images of stars"));
        assert!(s(r"\brout(e|es|ing)\b", "plan routes"));
        assert!(s(r"operat\w* on patient", "operating on patients"));
        assert!(s(r"servers?\b", "maintain server"));
        assert!(s(r"[a-c]x{2,3}$", "bxx"));
        assert!(!s(r"[^a-c]x", "ax"));
        assert!(s(r"x-ray", "take x-rays"));
        assert!(Rx::new("(ab").is_err());
        assert!(Rx::new("ab)").is_err());
        assert!(Rx::new("*a").is_err());
    }
}
