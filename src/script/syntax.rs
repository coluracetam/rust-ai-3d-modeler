//! The grammar of geometry scripts: from text to the tree that `script` runs.
use std::collections::HashSet;
use std::rc::Rc;

/// How deep brackets, blocks and calls can be inside each other, and how many signs or methods can
/// follow each other. Running a script follows its tree, so this is what keeps the stack in bounds.
const MAX_DEPTH: usize = 100;
const MAX_CHAIN: usize = 1000;
const MAX_LENGTH: usize = 200_000;

const WORDS: &[&str] = &[
    "let", "fn", "if", "else", "for", "in", "while", "return", "break", "continue", "true", "false", "null",
];
/// Longer ones first, so that `..=` is not read as `..`.
const SIGNS: &[&str] = &[
    "..=", "..", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "(", ")", "{", "}", "[", "]", ",", ":", ";",
    ".", "+", "-", "*", "/", "%", "!", "=", "<", ">",
];
/// Signs between two values, from the ones that bind least to the ones that bind most.
const LEVELS: &[&[&str]] = &[&["||"], &["&&"], &["==", "!="], &["<=", ">=", "<", ">"], &["+", "-"], &["*", "/", "%"]];

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(Rc<str>),
    Num(f64),
    Text(Rc<str>),
    Sign(&'static str),
    End,
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    line: u32,
    /// Whether it is the first on its line.
    first: bool,
}

pub struct Program {
    pub block: Block,
    /// Every name and text in the script, to find parameters that it never uses.
    pub words: HashSet<Rc<str>>,
    /// Whether it takes parameters by names that it works out.
    pub open_params: bool,
}

#[derive(Default)]
pub struct Block {
    /// Functions can be called before they are written down.
    pub functions: Vec<(Rc<str>, Rc<Function>)>,
    pub steps: Vec<Stmt>,
}

pub struct Function {
    pub params: Vec<Rc<str>>,
    pub body: Block,
}

pub struct Stmt {
    pub line: u32,
    pub kind: Kind,
}

pub enum Kind {
    Let(Rc<str>, Expr),
    /// A variable or a place in it, the sign of `+=` and its like, and the value.
    Assign(Expr, Option<&'static str>, Expr),
    If(Expr, Block, Block),
    /// Over a list, or over whole numbers up to the second value; `true` with that one.
    For(Rc<str>, Expr, Option<(Expr, bool)>, Block),
    While(Expr, Block),
    Return(Option<Expr>),
    Break,
    Continue,
    Expr(Expr),
}

pub enum Expr {
    Null,
    Bool(bool),
    Num(f64),
    Text(Rc<str>),
    Name(Rc<str>),
    List(Vec<Expr>),
    Map(Vec<(Rc<str>, Expr)>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary(&'static str, Box<(Expr, Expr)>),
    Call(u32, Rc<str>, Vec<Expr>),
    Method(u32, Box<Expr>, Rc<str>, Vec<Expr>),
    Field(Box<Expr>, Rc<str>),
    Index(Box<(Expr, Expr)>),
}

fn lex(source: &str) -> Result<Vec<Token>, String> {
    let (mut rest, mut line, mut first) = (source, 1, true);
    let mut tokens = Vec::new();
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() {
            (line, first) = if c == '\n' { (line + 1, true) } else { (line, first) };
            rest = &rest[c.len_utf8()..];
            continue;
        }
        if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
            continue;
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            let end = comment.find("*/").ok_or_else(|| format!("Line {line}: this comment has no end"))?;
            let lines = comment[..end].matches('\n').count() as u32;
            (line, first) = (line + lines, first || lines > 0);
            rest = &comment[end + 2..];
            continue;
        }
        let run = |from: usize, of: fn(char) -> bool| from + rest[from..].find(|c| !of(c)).unwrap_or(rest.len() - from);
        let digit = |at: usize| rest[at..].starts_with(|c: char| c.is_ascii_digit());
        let digits = |from: usize| run(from, |c| c.is_ascii_digit());
        let (tok, used) = if c == '"' || c == '\'' {
            text(rest, c).ok_or_else(|| format!("Line {line}: this text has no end on its line"))?
        } else if c.is_ascii_digit() || (c == '.' && digit(1)) {
            let mut end = digits(0);
            if rest[end..].starts_with('.') && digit(end + 1) {
                end = digits(end + 1);
            }
            if rest[end..].starts_with(['e', 'E']) {
                let signed = end + 1 + usize::from(rest[end + 1..].starts_with(['+', '-']));
                if digit(signed) {
                    end = digits(signed);
                }
            }
            (Tok::Num(rest[..end].parse().map_err(|_| format!("Line {line}: {} is not a number", &rest[..end]))?), end)
        } else if c.is_ascii_alphabetic() || c == '_' {
            let end = run(0, |c| c.is_ascii_alphanumeric() || c == '_');
            (Tok::Name(rest[..end].into()), end)
        } else {
            let sign = SIGNS.iter().find(|sign| rest.starts_with(**sign));
            let sign = sign.ok_or_else(|| format!("Line {line}: '{c}' means nothing here"))?;
            (Tok::Sign(sign), sign.len())
        };
        tokens.push(Token { tok, line, first });
        (rest, first) = (&rest[used..], false);
    }
    tokens.push(Token { tok: Tok::End, line, first: true });
    Ok(tokens)
}

/// A text in quotes at the start of `rest`, and how long it is there.
fn text(rest: &str, quote: char) -> Option<(Tok, usize)> {
    let mut out = String::new();
    let mut chars = rest.char_indices().skip(1);
    loop {
        match chars.next()? {
            (at, c) if c == quote => return Some((Tok::Text(out.into()), at + 1)),
            (_, '\n') => return None,
            (_, '\\') => out.push(match chars.next()?.1 {
                'n' => '\n',
                't' => '\t',
                other => other,
            }),
            (_, c) => out.push(c),
        }
    }
}

pub fn parse(source: &str) -> Result<Program, String> {
    if source.len() > MAX_LENGTH {
        return Err(format!("The script is longer than {MAX_LENGTH} characters"));
    }
    let tokens = lex(source)?;
    let words = tokens.iter().filter_map(|t| match &t.tok {
        Tok::Name(word) | Tok::Text(word) => Some(word.clone()),
        _ => None,
    });
    let words = words.collect();
    // `params.width` and `param("width")` name what they take; `params[key]` does not.
    let name = |i: usize, word: &str| matches!(tokens.get(i).map(|t| &t.tok), Some(Tok::Name(name)) if **name == *word);
    let tok = |i: usize| tokens.get(i).map(|t| &t.tok);
    let open_params = (0..tokens.len()).any(|i| {
        name(i, "params") && tok(i + 1) != Some(&Tok::Sign("."))
            || name(i, "param") && !matches!(tok(i + 2), Some(Tok::Text(_)))
    });
    let mut parser = Parser { tokens, at: 0, depth: 0 };
    let block = parser.steps(&Tok::End)?;
    Ok(Program { block, words, open_params })
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    /// The next token. The last one is `End` and is never passed.
    fn next(&self) -> &Token {
        &self.tokens[self.at]
    }

    fn take(&mut self) -> Tok {
        let tok = self.next().tok.clone();
        self.at = (self.at + 1).min(self.tokens.len() - 1);
        tok
    }

    fn is(&self, sign: &str) -> bool {
        matches!(self.next().tok, Tok::Sign(s) if s == sign)
    }

    fn skip(&mut self, sign: &str) -> bool {
        let found = self.is(sign);
        if found {
            self.take();
        }
        found
    }

    fn skip_word(&mut self, word: &str) -> bool {
        let found = matches!(&self.next().tok, Tok::Name(name) if **name == *word);
        if found {
            self.take();
        }
        found
    }

    fn wanted(&self, what: &str) -> String {
        let found = match &self.next().tok {
            Tok::Name(name) => format!("`{name}`"),
            Tok::Num(n) => format!("the number {n}"),
            Tok::Text(text) => format!("the text \"{text}\""),
            Tok::Sign(sign) => format!("`{sign}`"),
            Tok::End => "the end of the script".into(),
        };
        format!("Line {}: expected {what}, but there is {found}", self.next().line)
    }

    fn need(&mut self, sign: &str) -> Result<(), String> {
        if self.skip(sign) { Ok(()) } else { Err(self.wanted(&format!("`{sign}`"))) }
    }

    fn name(&mut self, what: &str) -> Result<Rc<str>, String> {
        match &self.next().tok {
            Tok::Name(name) if !WORDS.contains(&&**name) => {
                let name = name.clone();
                self.take();
                Ok(name)
            }
            _ => Err(self.wanted(what)),
        }
    }

    fn deeper<T>(&mut self, part: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        if self.depth >= MAX_DEPTH {
            return Err(format!("Line {}: more than {MAX_DEPTH} things are inside each other here", self.next().line));
        }
        self.depth += 1;
        let done = part(self);
        self.depth -= 1;
        done
    }

    fn too_long(&self, count: usize) -> Result<(), String> {
        if count > MAX_CHAIN {
            return Err(format!("Line {}: this is too long for one expression; use a loop or a variable", self.next().line));
        }
        Ok(())
    }

    /// Steps up to `end`, which is taken too.
    fn steps(&mut self, end: &Tok) -> Result<Block, String> {
        let mut block = Block::default();
        loop {
            while self.skip(";") {}
            if self.next().tok == *end {
                self.take();
                return Ok(block);
            }
            if self.next().tok == Tok::End {
                return Err(self.wanted("`}`"));
            }
            let line = self.next().line;
            if self.skip_word("fn") {
                let name = self.name("a name for the function")?;
                if block.functions.iter().any(|(other, _)| *other == name) {
                    return Err(format!("Line {line}: there are two functions called `{name}`"));
                }
                self.need("(")?;
                let params = self.list(")", |p| p.name("a name for the value"))?;
                block.functions.push((name, Rc::new(Function { params, body: self.block()? })));
            } else {
                let kind = self.step()?;
                block.steps.push(Stmt { line, kind });
            }
        }
    }

    fn block(&mut self) -> Result<Block, String> {
        self.need("{")?;
        self.deeper(|p| p.steps(&Tok::Sign("}")))
    }

    /// Things with commas between them up to `end`, which is taken too.
    fn list<T>(&mut self, end: &str, item: impl Fn(&mut Self) -> Result<T, String>) -> Result<Vec<T>, String> {
        let mut items = Vec::new();
        while !self.skip(end) {
            items.push(item(self)?);
            if !self.skip(",") && !self.is(end) {
                return Err(self.wanted(&format!("`,` or `{end}`")));
            }
        }
        Ok(items)
    }

    fn step(&mut self) -> Result<Kind, String> {
        if self.skip_word("if") {
            let condition = self.expr()?;
            let then = self.block()?;
            let line = self.next().line;
            let otherwise = match self.skip_word("else") {
                false => Block::default(),
                true if matches!(&self.next().tok, Tok::Name(name) if **name == *"if") => {
                    let kind = self.deeper(Self::step)?;
                    Block { functions: Vec::new(), steps: vec![Stmt { line, kind }] }
                }
                true => self.block()?,
            };
            return Ok(Kind::If(condition, then, otherwise));
        }
        if self.skip_word("for") {
            let name = self.name("a name for the loop")?;
            if !self.skip_word("in") {
                return Err(self.wanted("`in`"));
            }
            let from = self.expr()?;
            let to = match (self.skip("..="), self.skip("..")) {
                (false, false) => None,
                (with_last, _) => Some((self.expr()?, with_last)),
            };
            return Ok(Kind::For(name, from, to, self.block()?));
        }
        if self.skip_word("while") {
            return Ok(Kind::While(self.expr()?, self.block()?));
        }
        let kind = if self.skip_word("let") {
            let name = self.name("a name for the variable")?;
            self.need("=")?;
            Kind::Let(name, self.expr()?)
        } else if self.skip_word("return") {
            let next = self.next();
            let nothing = next.first || matches!(next.tok, Tok::Sign(";" | "}"));
            Kind::Return(if nothing { None } else { Some(self.expr()?) })
        } else if self.skip_word("break") {
            Kind::Break
        } else if self.skip_word("continue") {
            Kind::Continue
        } else {
            let line = self.next().line;
            let value = self.expr()?;
            let sign = ["=", "+=", "-=", "*=", "/="].into_iter().find(|sign| self.skip(sign));
            match sign {
                None => Kind::Expr(value),
                Some(sign) => {
                    if !is_place(&value) {
                        return Err(format!("Line {line}: only a variable, or a place in one such as a[0] or a.b, can be set"));
                    }
                    let op = LEVELS.iter().flat_map(|level| level.iter()).find(|op| sign.len() == 2 && sign.starts_with(**op));
                    Kind::Assign(value, op.copied(), self.expr()?)
                }
            }
        };
        let next = self.next();
        if next.first || matches!(next.tok, Tok::Sign(";" | "}")) {
            return Ok(kind);
        }
        Err(self.wanted("`;` or a new line"))
    }

    fn expr(&mut self) -> Result<Expr, String> {
        self.deeper(|p| p.binary(0))
    }

    fn binary(&mut self, level: usize) -> Result<Expr, String> {
        let Some(signs) = LEVELS.get(level) else { return self.unary() };
        let mut left = self.binary(level + 1)?;
        let mut count = 0;
        while let Some(sign) = signs.iter().find(|sign| self.skip(sign)) {
            count += 1;
            self.too_long(count)?;
            left = Expr::Binary(sign, Box::new((left, self.binary(level + 1)?)));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.skip("-") {
            return Ok(Expr::Neg(Box::new(self.deeper(Self::unary)?)));
        }
        if self.skip("!") {
            return Ok(Expr::Not(Box::new(self.deeper(Self::unary)?)));
        }
        let mut value = self.single()?;
        for count in 0.. {
            self.too_long(count)?;
            let Token { line, first, .. } = *self.next();
            if self.skip(".") {
                let Tok::Name(name) = self.next().tok.clone() else { return Err(self.wanted("a name after the dot")) };
                self.take();
                value = if self.is("(") && !self.next().first {
                    self.take();
                    Expr::Method(line, Box::new(value), name, self.list(")", Self::expr)?)
                } else {
                    Expr::Field(Box::new(value), name)
                };
            } else if !first && self.skip("[") {
                let index = self.expr()?;
                self.need("]")?;
                value = Expr::Index(Box::new((value, index)));
            } else {
                break;
            }
        }
        Ok(value)
    }

    fn single(&mut self) -> Result<Expr, String> {
        let Token { tok, line, .. } = self.next().clone();
        let value = match tok {
            Tok::Num(n) => Expr::Num(n),
            Tok::Text(text) => Expr::Text(text),
            Tok::Name(name) => match &*name {
                "null" => Expr::Null,
                "true" => Expr::Bool(true),
                "false" => Expr::Bool(false),
                word if WORDS.contains(&word) => return Err(self.wanted("a value")),
                _ => {
                    self.take();
                    if self.is("(") && !self.next().first {
                        self.take();
                        return Ok(Expr::Call(line, name, self.list(")", Self::expr)?));
                    }
                    return Ok(Expr::Name(name));
                }
            },
            Tok::Sign("(") => {
                self.take();
                let value = self.expr()?;
                self.need(")")?;
                return Ok(value);
            }
            Tok::Sign("[") => {
                self.take();
                return Ok(Expr::List(self.list("]", Self::expr)?));
            }
            Tok::Sign("{") => {
                self.take();
                return Ok(Expr::Map(self.list("}", |p| {
                    let (Tok::Name(key) | Tok::Text(key)) = p.next().tok.clone() else {
                        return Err(p.wanted("a name such as {width: 1}"));
                    };
                    p.take();
                    p.need(":")?;
                    Ok((key, p.expr()?))
                })?));
            }
            _ => return Err(self.wanted("a value")),
        };
        self.take();
        Ok(value)
    }
}

/// Whether it is a variable or a place in one.
pub fn is_place(expr: &Expr) -> bool {
    match expr {
        Expr::Name(_) => true,
        Expr::Field(of, _) => is_place(of),
        Expr::Index(pair) => is_place(&pair.0),
        _ => false,
    }
}
