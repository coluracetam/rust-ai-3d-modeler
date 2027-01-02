//! Sandboxed, zero-dependency procedural geometry scripting engine (`run_geometry_script` and
//! `PartRecipe::Script`). Exposes a clean Rust/JS-like language with native 3D vectors, math,
//! noise, splines, mesh constructors, fluent mesh transforms/booleans/bevels/deformers, and
//! strict step/recursion/triangle budgets.
use crate::curves::{CurveMode, resample_closed_ring_3d, sample_2d_shape, sample_curve_2d, sample_curve_3d};
use crate::mesh::Mesh;
use crate::modeling::{BooleanOp, axis_index};
use crate::modeling_ops::{self as ops, Deform};
use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const MAX_STEPS: usize = 250_000;
pub const MAX_CALL_DEPTH: usize = 48;
pub const MAX_EMITTED_PARTS: usize = 512;
pub const MAX_TOTAL_TRIANGLES: usize = 300_000;

/// One part emitted by a geometry script via `emit(name, mesh, opts?)`.
#[derive(Clone, Debug)]
pub struct ScriptPart {
    pub name: String,
    pub mesh: Mesh,
    pub color: [f32; 3],
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
    pub flat_shading: Option<bool>,
    pub position: Vec3,
    pub rotation_deg: Vec3,
    pub scale: Vec3,
}

#[derive(Clone, Debug)]
pub struct ScriptOutput {
    pub parts: Vec<ScriptPart>,
    pub return_mesh: Option<Mesh>,
    pub logs: Vec<String>,
    pub steps_used: usize,
}

// ---------------------------------------------------------------------------
// Lexer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Num(f64),
    Str(String),
    Let,
    Fn,
    If,
    Else,
    For,
    In,
    While,
    Return,
    Break,
    Continue,
    True,
    False,
    Null,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semi,
    Dot,
    DotDot,
    DotDotEq,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
    Eq,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    AndAnd,
    OrOr,
    Eof,
}

fn lex(src: &str) -> Result<Vec<(Tok, usize)>, String> {
    let bytes = src.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut line = 1usize;
    let mut out = Vec::new();
    while i < n {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            if b == b'\n' {
                line += 1;
            }
            i += 1;
            continue;
        }
        // Comments
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            while i < n && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < n && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            if i + 1 >= n {
                return Err(format!("Line {line}: unterminated block comment"));
            }
            i += 2;
            continue;
        }
        // Strings
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            let mut s = String::new();
            while i < n && bytes[i] != quote {
                if bytes[i] == b'\\' && i + 1 < n {
                    i += 1;
                    match bytes[i] {
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        b'\\' => s.push('\\'),
                        b'"' => s.push('"'),
                        b'\'' => s.push('\''),
                        other => s.push(other as char),
                    }
                } else {
                    if bytes[i] == b'\n' {
                        line += 1;
                    }
                    let ch = src[i..].chars().next().unwrap();
                    s.push(ch);
                    i += ch.len_utf8();
                    continue;
                }
                i += 1;
            }
            if i >= n {
                return Err(format!("Line {line}: unterminated string literal"));
            }
            i += 1;
            out.push((Tok::Str(s), line));
            continue;
        }
        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            while i < n && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < n && bytes[i] == b'.' && i + 1 < n && bytes[i + 1].is_ascii_digit() {
                i += 1;
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            if i < n && (bytes[i] == b'e' || bytes[i] == b'E') {
                i += 1;
                if i < n && (bytes[i] == b'+' || bytes[i] == b'-') {
                    i += 1;
                }
                while i < n && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let num: f64 = src[start..i]
                .parse()
                .map_err(|_| format!("Line {line}: invalid number '{}'", &src[start..i]))?;
            out.push((Tok::Num(num), line));
            continue;
        }
        // Identifiers & keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < n && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &src[start..i];
            let tok = match word {
                "let" => Tok::Let,
                "fn" => Tok::Fn,
                "if" => Tok::If,
                "else" => Tok::Else,
                "for" => Tok::For,
                "in" => Tok::In,
                "while" => Tok::While,
                "return" => Tok::Return,
                "break" => Tok::Break,
                "continue" => Tok::Continue,
                "true" => Tok::True,
                "false" => Tok::False,
                "null" | "nil" => Tok::Null,
                _ => Tok::Ident(word.to_string()),
            };
            out.push((tok, line));
            continue;
        }
        // Punctuation & multi-char operators
        let next = if i + 1 < n { bytes[i + 1] } else { 0 };
        let next2 = if i + 2 < n { bytes[i + 2] } else { 0 };
        let (tok, adv) = match (b, next, next2) {
            (b'.', b'.', b'=') => (Tok::DotDotEq, 3),
            (b'.', b'.', _) => (Tok::DotDot, 2),
            (b'=', b'=', _) => (Tok::EqEq, 2),
            (b'!', b'=', _) => (Tok::BangEq, 2),
            (b'<', b'=', _) => (Tok::LtEq, 2),
            (b'>', b'=', _) => (Tok::GtEq, 2),
            (b'&', b'&', _) => (Tok::AndAnd, 2),
            (b'|', b'|', _) => (Tok::OrOr, 2),
            (b'+', b'=', _) => (Tok::PlusEq, 2),
            (b'-', b'=', _) => (Tok::MinusEq, 2),
            (b'*', b'=', _) => (Tok::StarEq, 2),
            (b'/', b'=', _) => (Tok::SlashEq, 2),
            (b'(', _, _) => (Tok::LParen, 1),
            (b')', _, _) => (Tok::RParen, 1),
            (b'{', _, _) => (Tok::LBrace, 1),
            (b'}', _, _) => (Tok::RBrace, 1),
            (b'[', _, _) => (Tok::LBracket, 1),
            (b']', _, _) => (Tok::RBracket, 1),
            (b',', _, _) => (Tok::Comma, 1),
            (b':', _, _) => (Tok::Colon, 1),
            (b';', _, _) => (Tok::Semi, 1),
            (b'.', _, _) => (Tok::Dot, 1),
            (b'+', _, _) => (Tok::Plus, 1),
            (b'-', _, _) => (Tok::Minus, 1),
            (b'*', _, _) => (Tok::Star, 1),
            (b'/', _, _) => (Tok::Slash, 1),
            (b'%', _, _) => (Tok::Percent, 1),
            (b'!', _, _) => (Tok::Bang, 1),
            (b'=', _, _) => (Tok::Eq, 1),
            (b'<', _, _) => (Tok::Lt, 1),
            (b'>', _, _) => (Tok::Gt, 1),
            _ => {
                return Err(format!("Line {line}: unexpected character '{}'", b as char));
            }
        };
        out.push((tok, line));
        i += adv;
    }
    out.push((Tok::Eof, line));
    Ok(out)
}

// ---------------------------------------------------------------------------
// AST & Recursive-Descent Parser
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Stmt {
    Let(String, Expr),
    Assign(String, AssignOp, Expr),
    IndexAssign(Expr, Expr, Expr),
    If(Expr, Vec<Stmt>, Option<Vec<Stmt>>),
    ForRange { var: String, start: Expr, end: Expr, inclusive: bool, body: Vec<Stmt> },
    ForEach { var: String, iter: Expr, body: Vec<Stmt> },
    While(Expr, Vec<Stmt>),
    FnDef { name: String, params: Vec<String>, body: Vec<Stmt> },
    Return(Option<Expr>),
    Break,
    Continue,
    Expr(Expr),
}

#[derive(Copy, Clone, Debug)]
enum AssignOp { Set, Add, Sub, Mul, Div }

#[derive(Clone, Debug)]
enum Expr {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Var(String),
    List(Vec<Expr>),
    Map(Vec<(String, Expr)>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Method(Box<Expr>, String, Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
}

#[derive(Copy, Clone, Debug)]
enum UnOp { Neg, Not }

#[derive(Copy, Clone, Debug)]
enum BinOp { Add, Sub, Mul, Div, Rem, Eq, Ne, Lt, Le, Gt, Ge, And, Or }

struct Parser {
    toks: Vec<(Tok, usize)>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).map(|(t, _)| t).unwrap_or(&Tok::Eof)
    }
    fn line(&self) -> usize {
        self.toks.get(self.pos).map(|(_, l)| *l).unwrap_or(0)
    }
    fn bump(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        t
    }
    fn eat(&mut self, expected: &Tok) -> bool {
        if self.peek() == expected {
            self.bump();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, expected: &Tok, msg: &str) -> Result<(), String> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(format!("Line {}: expected {msg}, found {:?}", self.line(), self.peek()))
        }
    }
    fn expect_ident(&mut self, what: &str) -> Result<String, String> {
        match self.bump() {
            Tok::Ident(s) => Ok(s),
            other => Err(format!("Line {}: expected {what}, found {other:?}", self.line())),
        }
    }

    fn parse_program(&mut self) -> Result<Vec<Stmt>, String> {
        let mut stmts = Vec::new();
        while self.peek() != &Tok::Eof {
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, String> {
        self.expect(&Tok::LBrace, "'{'")?;
        let mut stmts = Vec::new();
        while self.peek() != &Tok::RBrace && self.peek() != &Tok::Eof {
            stmts.push(self.parse_stmt()?);
        }
        self.expect(&Tok::RBrace, "'}'")?;
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, String> {
        while self.eat(&Tok::Semi) {}
        match self.peek().clone() {
            Tok::Let => {
                self.bump();
                let name = self.expect_ident("variable name")?;
                self.expect(&Tok::Eq, "'='")?;
                let val = self.parse_expr()?;
                self.eat(&Tok::Semi);
                Ok(Stmt::Let(name, val))
            }
            Tok::Fn => {
                self.bump();
                let name = self.expect_ident("function name")?;
                self.expect(&Tok::LParen, "'('")?;
                let mut params = Vec::new();
                if self.peek() != &Tok::RParen {
                    loop {
                        params.push(self.expect_ident("parameter name")?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                        if self.peek() == &Tok::RParen {
                            break;
                        }
                    }
                }
                self.expect(&Tok::RParen, "')'")?;
                let body = self.parse_block()?;
                Ok(Stmt::FnDef { name, params, body })
            }
            Tok::If => {
                self.bump();
                let cond = self.parse_expr()?;
                let then_b = self.parse_block()?;
                let else_b = if self.eat(&Tok::Else) {
                    if self.peek() == &Tok::If {
                        Some(vec![self.parse_stmt()?])
                    } else {
                        Some(self.parse_block()?)
                    }
                } else {
                    None
                };
                Ok(Stmt::If(cond, then_b, else_b))
            }
            Tok::For => {
                self.bump();
                let var = self.expect_ident("loop variable")?;
                self.expect(&Tok::In, "'in'")?;
                let first = self.parse_expr()?;
                if self.eat(&Tok::DotDot) {
                    let end = self.parse_expr()?;
                    let body = self.parse_block()?;
                    Ok(Stmt::ForRange { var, start: first, end, inclusive: false, body })
                } else if self.eat(&Tok::DotDotEq) {
                    let end = self.parse_expr()?;
                    let body = self.parse_block()?;
                    Ok(Stmt::ForRange { var, start: first, end, inclusive: true, body })
                } else {
                    let body = self.parse_block()?;
                    Ok(Stmt::ForEach { var, iter: first, body })
                }
            }
            Tok::While => {
                self.bump();
                let cond = self.parse_expr()?;
                let body = self.parse_block()?;
                Ok(Stmt::While(cond, body))
            }
            Tok::Return => {
                self.bump();
                let val = if matches!(self.peek(), Tok::Semi | Tok::RBrace | Tok::Eof) {
                    None
                } else {
                    Some(self.parse_expr()?)
                };
                self.eat(&Tok::Semi);
                Ok(Stmt::Return(val))
            }
            Tok::Break => {
                self.bump();
                self.eat(&Tok::Semi);
                Ok(Stmt::Break)
            }
            Tok::Continue => {
                self.bump();
                self.eat(&Tok::Semi);
                Ok(Stmt::Continue)
            }
            _ => {
                let expr = self.parse_expr()?;
                let assign_op = match self.peek() {
                    Tok::Eq => Some(AssignOp::Set),
                    Tok::PlusEq => Some(AssignOp::Add),
                    Tok::MinusEq => Some(AssignOp::Sub),
                    Tok::StarEq => Some(AssignOp::Mul),
                    Tok::SlashEq => Some(AssignOp::Div),
                    _ => None,
                };
                if let Some(op) = assign_op {
                    self.bump();
                    let rhs = self.parse_expr()?;
                    self.eat(&Tok::Semi);
                    match expr {
                        Expr::Var(name) => Ok(Stmt::Assign(name, op, rhs)),
                        Expr::Index(target, idx) if matches!(op, AssignOp::Set) => {
                            Ok(Stmt::IndexAssign(*target, *idx, rhs))
                        }
                        _ => Err(format!("Line {}: invalid assignment target", self.line())),
                    }
                } else {
                    self.eat(&Tok::Semi);
                    Ok(Stmt::Expr(expr))
                }
            }
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_or()
    }
    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_and()?;
        while self.eat(&Tok::OrOr) {
            lhs = Expr::Binary(BinOp::Or, Box::new(lhs), Box::new(self.parse_and()?));
        }
        Ok(lhs)
    }
    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_eq()?;
        while self.eat(&Tok::AndAnd) {
            lhs = Expr::Binary(BinOp::And, Box::new(lhs), Box::new(self.parse_eq()?));
        }
        Ok(lhs)
    }
    fn parse_eq(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_cmp()?;
        loop {
            let op = match self.peek() {
                Tok::EqEq => BinOp::Eq,
                Tok::BangEq => BinOp::Ne,
                _ => break,
            };
            self.bump();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_cmp()?));
        }
        Ok(lhs)
    }
    fn parse_cmp(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Tok::Lt => BinOp::Lt,
                Tok::LtEq => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::GtEq => BinOp::Ge,
                _ => break,
            };
            self.bump();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_add()?));
        }
        Ok(lhs)
    }
    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.bump();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_mul()?));
        }
        Ok(lhs)
    }
    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Rem,
                _ => break,
            };
            self.bump();
            lhs = Expr::Binary(op, Box::new(lhs), Box::new(self.parse_unary()?));
        }
        Ok(lhs)
    }
    fn parse_unary(&mut self) -> Result<Expr, String> {
        if self.eat(&Tok::Minus) {
            return Ok(Expr::Unary(UnOp::Neg, Box::new(self.parse_unary()?)));
        }
        if self.eat(&Tok::Bang) {
            return Ok(Expr::Unary(UnOp::Not, Box::new(self.parse_unary()?)));
        }
        self.parse_postfix()
    }
    fn parse_arg_list(&mut self) -> Result<Vec<Expr>, String> {
        self.expect(&Tok::LParen, "'('")?;
        let mut args = Vec::new();
        if self.peek() != &Tok::RParen {
            loop {
                args.push(self.parse_expr()?);
                if !self.eat(&Tok::Comma) {
                    break;
                }
                if self.peek() == &Tok::RParen {
                    break;
                }
            }
        }
        self.expect(&Tok::RParen, "')'")?;
        Ok(args)
    }
    fn parse_postfix(&mut self) -> Result<Expr, String> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.eat(&Tok::Dot) {
                let name = self.expect_ident("field or method name")?;
                if self.peek() == &Tok::LParen {
                    let args = self.parse_arg_list()?;
                    expr = Expr::Method(Box::new(expr), name, args);
                } else {
                    expr = Expr::Field(Box::new(expr), name);
                }
            } else if self.eat(&Tok::LBracket) {
                let idx = self.parse_expr()?;
                self.expect(&Tok::RBracket, "']'")?;
                expr = Expr::Index(Box::new(expr), Box::new(idx));
            } else {
                break;
            }
        }
        Ok(expr)
    }
    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.bump() {
            Tok::Null => Ok(Expr::Null),
            Tok::True => Ok(Expr::Bool(true)),
            Tok::False => Ok(Expr::Bool(false)),
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Ident(name) => {
                if self.peek() == &Tok::LParen {
                    let args = self.parse_arg_list()?;
                    Ok(Expr::Call(name, args))
                } else {
                    Ok(Expr::Var(name))
                }
            }
            Tok::LParen => {
                let e = self.parse_expr()?;
                self.expect(&Tok::RParen, "')'")?;
                Ok(e)
            }
            Tok::LBracket => {
                let mut items = Vec::new();
                if self.peek() != &Tok::RBracket {
                    loop {
                        items.push(self.parse_expr()?);
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                        if self.peek() == &Tok::RBracket {
                            break;
                        }
                    }
                }
                self.expect(&Tok::RBracket, "']'")?;
                Ok(Expr::List(items))
            }
            Tok::LBrace => {
                let mut entries = Vec::new();
                if self.peek() != &Tok::RBrace {
                    loop {
                        let key = match self.bump() {
                            Tok::Ident(s) | Tok::Str(s) => s,
                            other => {
                                return Err(format!(
                                    "Line {}: expected map key, found {other:?}",
                                    self.line()
                                ));
                            }
                        };
                        self.expect(&Tok::Colon, "':'")?;
                        let val = self.parse_expr()?;
                        entries.push((key, val));
                        if !self.eat(&Tok::Comma) {
                            break;
                        }
                        if self.peek() == &Tok::RBrace {
                            break;
                        }
                    }
                }
                self.expect(&Tok::RBrace, "'}'")?;
                Ok(Expr::Map(entries))
            }
            other => Err(format!("Line {}: unexpected token {other:?}", self.line())),
        }
    }
}

// ---------------------------------------------------------------------------
// Runtime Values & Evaluator
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Val>),
    Map(BTreeMap<String, Val>),
    Mesh(Mesh),
}

impl Val {
    fn from_json(v: &Value) -> Self {
        match v {
            Value::Null => Val::Null,
            Value::Bool(b) => Val::Bool(*b),
            Value::Number(n) => Val::Num(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => Val::Str(s.clone()),
            Value::Array(a) => Val::List(a.iter().map(Val::from_json).collect()),
            Value::Object(o) => {
                let mut m = BTreeMap::new();
                for (k, val) in o {
                    m.insert(k.clone(), Val::from_json(val));
                }
                Val::Map(m)
            }
        }
    }

    fn truthy(&self) -> bool {
        match self {
            Val::Null => false,
            Val::Bool(b) => *b,
            Val::Num(n) => *n != 0.0,
            Val::Str(s) => !s.is_empty(),
            Val::List(l) => !l.is_empty(),
            Val::Map(m) => !m.is_empty(),
            Val::Mesh(_) => true,
        }
    }

    fn as_f32(&self) -> Result<f32, String> {
        match self {
            Val::Num(n) if n.is_finite() => Ok(*n as f32),
            other => Err(format!("Expected number, got {}", other.type_name())),
        }
    }

    fn as_f64(&self) -> Result<f64, String> {
        match self {
            Val::Num(n) if n.is_finite() => Ok(*n),
            other => Err(format!("Expected number, got {}", other.type_name())),
        }
    }

    fn as_usize(&self) -> Result<usize, String> {
        let n = self.as_f64()?;
        if n < 0.0 {
            return Err("Expected non-negative integer".into());
        }
        Ok(n.round() as usize)
    }

    fn as_str(&self) -> Result<&str, String> {
        match self {
            Val::Str(s) => Ok(s.as_str()),
            other => Err(format!("Expected string, got {}", other.type_name())),
        }
    }

    fn as_vec2(&self) -> Result<Vec2, String> {
        match self {
            Val::List(l) if l.len() >= 2 => Ok(Vec2::new(l[0].as_f32()?, l[1].as_f32()?)),
            other => Err(format!("Expected [x, y] list, got {}", other.type_name())),
        }
    }

    fn as_vec3(&self) -> Result<Vec3, String> {
        match self {
            Val::List(l) if l.len() >= 3 => {
                Ok(Vec3::new(l[0].as_f32()?, l[1].as_f32()?, l[2].as_f32()?))
            }
            other => Err(format!("Expected [x, y, z] list, got {}", other.type_name())),
        }
    }

    fn as_mesh(&self) -> Result<&Mesh, String> {
        match self {
            Val::Mesh(m) => Ok(m),
            other => Err(format!("Expected Mesh, got {}", other.type_name())),
        }
    }

    fn into_mesh(self) -> Result<Mesh, String> {
        match self {
            Val::Mesh(m) => Ok(m),
            other => Err(format!("Expected Mesh, got {}", other.type_name())),
        }
    }

    fn as_points2(&self) -> Result<Vec<Vec2>, String> {
        match self {
            Val::List(l) => l.iter().map(Val::as_vec2).collect(),
            other => Err(format!("Expected list of [x, y] points, got {}", other.type_name())),
        }
    }

    fn as_points3(&self) -> Result<Vec<Vec3>, String> {
        match self {
            Val::List(l) => l.iter().map(Val::as_vec3).collect(),
            other => Err(format!("Expected list of [x, y, z] points, got {}", other.type_name())),
        }
    }

    fn type_name(&self) -> &'static str {
        match self {
            Val::Null => "null",
            Val::Bool(_) => "bool",
            Val::Num(_) => "number",
            Val::Str(_) => "string",
            Val::List(_) => "list",
            Val::Map(_) => "map",
            Val::Mesh(_) => "mesh",
        }
    }

    fn eq_val(&self, other: &Val) -> bool {
        match (self, other) {
            (Val::Null, Val::Null) => true,
            (Val::Bool(a), Val::Bool(b)) => a == b,
            (Val::Num(a), Val::Num(b)) => (a - b).abs() < 1e-9,
            (Val::Str(a), Val::Str(b)) => a == b,
            _ => false,
        }
    }

    fn to_display(&self) -> String {
        match self {
            Val::Null => "null".into(),
            Val::Bool(b) => b.to_string(),
            Val::Num(n) => format!("{n:.4}"),
            Val::Str(s) => s.clone(),
            Val::List(l) => {
                let inner: Vec<String> = l.iter().map(Val::to_display).collect();
                format!("[{}]", inner.join(", "))
            }
            Val::Map(m) => {
                let inner: Vec<String> = m.iter().map(|(k, v)| format!("{k}: {}", v.to_display())).collect();
                format!("{{{}}}", inner.join(", "))
            }
            Val::Mesh(m) => format!("Mesh({} verts, {} faces)", m.positions.len(), m.faces.len()),
        }
    }
}

enum Flow {
    None(Val),
    Return(Val),
    Break,
    Continue,
}

struct UserFn {
    params: Vec<String>,
    body: Vec<Stmt>,
}

struct Vm {
    scopes: Vec<BTreeMap<String, Val>>,
    funcs: BTreeMap<String, UserFn>,
    params: BTreeMap<String, Val>,
    parts: Vec<ScriptPart>,
    logs: Vec<String>,
    steps: usize,
    depth: usize,
    total_triangles: usize,
}

impl Vm {
    fn new(params_json: &Value) -> Self {
        let params_map = match Val::from_json(params_json) {
            Val::Map(m) => m,
            _ => BTreeMap::new(),
        };
        let mut root = BTreeMap::new();
        root.insert("PI".into(), Val::Num(std::f64::consts::PI));
        root.insert("TAU".into(), Val::Num(std::f64::consts::TAU));
        root.insert("params".into(), Val::Map(params_map.clone()));
        Self {
            scopes: vec![root],
            funcs: BTreeMap::new(),
            params: params_map,
            parts: Vec::new(),
            logs: Vec::new(),
            steps: 0,
            depth: 0,
            total_triangles: 0,
        }
    }

    fn tick(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(format!(
                "Script exceeded execution limit ({MAX_STEPS} steps); check for infinite loops"
            ));
        }
        Ok(())
    }

    fn get_var(&self, name: &str) -> Result<Val, String> {
        for scope in self.scopes.iter().rev() {
            if let Some(v) = scope.get(name) {
                return Ok(v.clone());
            }
        }
        Err(format!("Undefined variable '{name}'"))
    }

    fn set_var(&mut self, name: &str, val: Val) -> Result<(), String> {
        for scope in self.scopes.iter_mut().rev() {
            if scope.contains_key(name) {
                scope.insert(name.to_string(), val);
                return Ok(());
            }
        }
        Err(format!("Cannot assign to undefined variable '{name}'; declare it with 'let' first"))
    }

    fn define_var(&mut self, name: String, val: Val) {
        self.scopes.last_mut().unwrap().insert(name, val);
    }

    fn exec_block(&mut self, stmts: &[Stmt]) -> Result<Flow, String> {
        self.scopes.push(BTreeMap::new());
        let mut last = Val::Null;
        for stmt in stmts {
            match self.exec_stmt(stmt)? {
                Flow::None(v) => last = v,
                other => {
                    self.scopes.pop();
                    return Ok(other);
                }
            }
        }
        self.scopes.pop();
        Ok(Flow::None(last))
    }

    fn exec_stmt(&mut self, stmt: &Stmt) -> Result<Flow, String> {
        self.tick()?;
        match stmt {
            Stmt::Let(name, expr) => {
                let v = self.eval_expr(expr)?;
                self.define_var(name.clone(), v);
                Ok(Flow::None(Val::Null))
            }
            Stmt::Assign(name, op, expr) => {
                let rhs = self.eval_expr(expr)?;
                let new_val = match op {
                    AssignOp::Set => rhs,
                    AssignOp::Add => self.apply_bin(BinOp::Add, self.get_var(name)?, rhs)?,
                    AssignOp::Sub => self.apply_bin(BinOp::Sub, self.get_var(name)?, rhs)?,
                    AssignOp::Mul => self.apply_bin(BinOp::Mul, self.get_var(name)?, rhs)?,
                    AssignOp::Div => self.apply_bin(BinOp::Div, self.get_var(name)?, rhs)?,
                };
                self.set_var(name, new_val)?;
                Ok(Flow::None(Val::Null))
            }
            Stmt::IndexAssign(target, idx_e, val_e) => {
                let Expr::Var(name) = target else {
                    return Err("Index assignment is only supported on a variable (e.g. arr[i] = v)".into());
                };
                let idx = self.eval_expr(idx_e)?;
                let val = self.eval_expr(val_e)?;
                let mut container = self.get_var(name)?;
                match (&mut container, idx) {
                    (Val::List(l), Val::Num(n)) => {
                        let i = n.round() as isize;
                        if i < 0 || (i as usize) >= l.len() {
                            return Err(format!("List index {i} out of bounds (len {})", l.len()));
                        }
                        l[i as usize] = val;
                    }
                    (Val::Map(m), Val::Str(k)) => {
                        m.insert(k, val);
                    }
                    _ => return Err("Invalid index assignment".into()),
                }
                self.set_var(name, container)?;
                Ok(Flow::None(Val::Null))
            }
            Stmt::FnDef { name, params, body } => {
                self.funcs.insert(
                    name.clone(),
                    UserFn {
                        params: params.clone(),
                        body: body.clone(),
                    },
                );
                Ok(Flow::None(Val::Null))
            }
            Stmt::If(cond, then_b, else_b) => {
                if self.eval_expr(cond)?.truthy() {
                    self.exec_block(then_b)
                } else if let Some(eb) = else_b {
                    self.exec_block(eb)
                } else {
                    Ok(Flow::None(Val::Null))
                }
            }
            Stmt::ForRange { var, start, end, inclusive, body } => {
                let s = self.eval_expr(start)?.as_f64()?.round() as i64;
                let e = self.eval_expr(end)?.as_f64()?.round() as i64;
                let limit = if *inclusive { e + 1 } else { e };
                for i in s..limit {
                    self.tick()?;
                    self.scopes.push(BTreeMap::new());
                    self.define_var(var.clone(), Val::Num(i as f64));
                    let mut stop = false;
                    let mut ret = None;
                    for st in body {
                        match self.exec_stmt(st)? {
                            Flow::None(_) => {}
                            Flow::Break => {
                                stop = true;
                                break;
                            }
                            Flow::Continue => break,
                            Flow::Return(v) => {
                                ret = Some(v);
                                break;
                            }
                        }
                    }
                    self.scopes.pop();
                    if let Some(v) = ret {
                        return Ok(Flow::Return(v));
                    }
                    if stop {
                        break;
                    }
                }
                Ok(Flow::None(Val::Null))
            }
            Stmt::ForEach { var, iter, body } => {
                let Val::List(items) = self.eval_expr(iter)? else {
                    return Err("for-in loop requires a list or integer range".into());
                };
                for item in items {
                    self.tick()?;
                    self.scopes.push(BTreeMap::new());
                    self.define_var(var.clone(), item);
                    let mut stop = false;
                    let mut ret = None;
                    for st in body {
                        match self.exec_stmt(st)? {
                            Flow::None(_) => {}
                            Flow::Break => {
                                stop = true;
                                break;
                            }
                            Flow::Continue => break,
                            Flow::Return(v) => {
                                ret = Some(v);
                                break;
                            }
                        }
                    }
                    self.scopes.pop();
                    if let Some(v) = ret {
                        return Ok(Flow::Return(v));
                    }
                    if stop {
                        break;
                    }
                }
                Ok(Flow::None(Val::Null))
            }
            Stmt::While(cond, body) => {
                while self.eval_expr(cond)?.truthy() {
                    self.tick()?;
                    match self.exec_block(body)? {
                        Flow::None(_) | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                }
                Ok(Flow::None(Val::Null))
            }
            Stmt::Return(expr) => {
                let v = match expr {
                    Some(e) => self.eval_expr(e)?,
                    None => Val::Null,
                };
                Ok(Flow::Return(v))
            }
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
            Stmt::Expr(e) => Ok(Flow::None(self.eval_expr(e)?)),
        }
    }

    fn eval_expr(&mut self, expr: &Expr) -> Result<Val, String> {
        self.tick()?;
        match expr {
            Expr::Null => Ok(Val::Null),
            Expr::Bool(b) => Ok(Val::Bool(*b)),
            Expr::Num(n) => Ok(Val::Num(*n)),
            Expr::Str(s) => Ok(Val::Str(s.clone())),
            Expr::Var(name) => self.get_var(name),
            Expr::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.eval_expr(it)?);
                }
                Ok(Val::List(out))
            }
            Expr::Map(entries) => {
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    map.insert(k.clone(), self.eval_expr(v)?);
                }
                Ok(Val::Map(map))
            }
            Expr::Unary(op, inner) => {
                let v = self.eval_expr(inner)?;
                match op {
                    UnOp::Not => Ok(Val::Bool(!v.truthy())),
                    UnOp::Neg => match v {
                        Val::Num(n) => Ok(Val::Num(-n)),
                        Val::List(l) => {
                            let mut out = Vec::with_capacity(l.len());
                            for item in l {
                                out.push(Val::Num(-item.as_f64()?));
                            }
                            Ok(Val::List(out))
                        }
                        other => Err(format!("Cannot negate {}", other.type_name())),
                    },
                }
            }
            Expr::Binary(BinOp::And, l, r) => {
                if !self.eval_expr(l)?.truthy() {
                    Ok(Val::Bool(false))
                } else {
                    Ok(Val::Bool(self.eval_expr(r)?.truthy()))
                }
            }
            Expr::Binary(BinOp::Or, l, r) => {
                if self.eval_expr(l)?.truthy() {
                    Ok(Val::Bool(true))
                } else {
                    Ok(Val::Bool(self.eval_expr(r)?.truthy()))
                }
            }
            Expr::Binary(op, l, r) => {
                let lv = self.eval_expr(l)?;
                let rv = self.eval_expr(r)?;
                self.apply_bin(*op, lv, rv)
            }
            Expr::Field(obj_e, field) => {
                let obj = self.eval_expr(obj_e)?;
                match obj {
                    Val::Map(m) => Ok(m.get(field).cloned().unwrap_or(Val::Null)),
                    Val::List(l) => match field.as_str() {
                        "x" | "r" if !l.is_empty() => Ok(l[0].clone()),
                        "y" | "g" if l.len() >= 2 => Ok(l[1].clone()),
                        "z" | "b" if l.len() >= 3 => Ok(l[2].clone()),
                        "len" => Ok(Val::Num(l.len() as f64)),
                        _ => Err(format!("Unknown list field '.{field}'")),
                    },
                    other => Err(format!("Cannot read field '.{field}' on {}", other.type_name())),
                }
            }
            Expr::Index(target_e, idx_e) => {
                let target = self.eval_expr(target_e)?;
                let idx = self.eval_expr(idx_e)?;
                match (target, idx) {
                    (Val::List(l), Val::Num(n)) => {
                        let i = n.round() as isize;
                        let i = if i < 0 { l.len() as isize + i } else { i };
                        if i < 0 || (i as usize) >= l.len() {
                            return Err(format!("List index {i} out of bounds (len {})", l.len()));
                        }
                        Ok(l[i as usize].clone())
                    }
                    (Val::Map(m), Val::Str(k)) => Ok(m.get(&k).cloned().unwrap_or(Val::Null)),
                    (t, i) => Err(format!("Cannot index {} with {}", t.type_name(), i.type_name())),
                }
            }
            Expr::Call(name, arg_exprs) => {
                let mut args = Vec::with_capacity(arg_exprs.len());
                for a in arg_exprs {
                    args.push(self.eval_expr(a)?);
                }
                self.call_func(name, args)
            }
            Expr::Method(recv_e, method, arg_exprs) => {
                // Special-case list.push(val) on a variable for natural imperative loops!
                if method == "push" {
                    if let Expr::Var(var_name) = recv_e.as_ref() {
                        if arg_exprs.len() != 1 {
                            return Err("list.push(x) takes 1 argument".into());
                        }
                        let item = self.eval_expr(&arg_exprs[0])?;
                        let mut v = self.get_var(var_name)?;
                        let Val::List(ref mut list) = v else {
                            return Err(format!("'{var_name}' is not a list"));
                        };
                        list.push(item);
                        self.set_var(var_name, v)?;
                        return Ok(Val::Null);
                    }
                }
                let recv = self.eval_expr(recv_e)?;
                let mut args = Vec::with_capacity(arg_exprs.len());
                for a in arg_exprs {
                    args.push(self.eval_expr(a)?);
                }
                self.call_method(recv, method, args)
            }
        }
    }

    fn apply_bin(&self, op: BinOp, l: Val, r: Val) -> Result<Val, String> {
        match op {
            BinOp::Eq => Ok(Val::Bool(l.eq_val(&r))),
            BinOp::Ne => Ok(Val::Bool(!l.eq_val(&r))),
            BinOp::Lt => Ok(Val::Bool(l.as_f64()? < r.as_f64()?)),
            BinOp::Le => Ok(Val::Bool(l.as_f64()? <= r.as_f64()?)),
            BinOp::Gt => Ok(Val::Bool(l.as_f64()? > r.as_f64()?)),
            BinOp::Ge => Ok(Val::Bool(l.as_f64()? >= r.as_f64()?)),
            BinOp::Add => match (l, r) {
                (Val::Num(a), Val::Num(b)) => Ok(Val::Num(a + b)),
                (Val::Str(a), b) => Ok(Val::Str(format!("{a}{}", b.to_display()))),
                (a, Val::Str(b)) => Ok(Val::Str(format!("{}{b}", a.to_display()))),
                (Val::List(a), Val::List(b)) if a.len() == b.len() && a.iter().all(|x| matches!(x, Val::Num(_))) && b.iter().all(|x| matches!(x, Val::Num(_))) => {
                    Ok(Val::List(a.into_iter().zip(b).map(|(x, y)| Val::Num(x.as_f64().unwrap() + y.as_f64().unwrap())).collect()))
                }
                (Val::List(mut a), Val::List(b)) => {
                    a.extend(b);
                    Ok(Val::List(a))
                }
                (Val::Mesh(mut a), Val::Mesh(b)) => {
                    crate::modeling::append(&mut a, &b);
                    Ok(Val::Mesh(a))
                }
                (a, b) => Err(format!("Cannot add {} and {}", a.type_name(), b.type_name())),
            },
            BinOp::Sub => match (l, r) {
                (Val::Num(a), Val::Num(b)) => Ok(Val::Num(a - b)),
                (Val::List(a), Val::List(b)) if a.len() == b.len() => {
                    let mut out = Vec::with_capacity(a.len());
                    for (x, y) in a.into_iter().zip(b) {
                        out.push(Val::Num(x.as_f64()? - y.as_f64()?));
                    }
                    Ok(Val::List(out))
                }
                (a, b) => Err(format!("Cannot subtract {} and {}", a.type_name(), b.type_name())),
            },
            BinOp::Mul => match (l, r) {
                (Val::Num(a), Val::Num(b)) => Ok(Val::Num(a * b)),
                (Val::List(a), Val::Num(s)) | (Val::Num(s), Val::List(a)) => {
                    let mut out = Vec::with_capacity(a.len());
                    for x in a {
                        out.push(Val::Num(x.as_f64()? * s));
                    }
                    Ok(Val::List(out))
                }
                (a, b) => Err(format!("Cannot multiply {} and {}", a.type_name(), b.type_name())),
            },
            BinOp::Div => match (l, r) {
                (Val::Num(a), Val::Num(b)) => {
                    if b.abs() < 1e-12 {
                        return Err("Division by zero".into());
                    }
                    Ok(Val::Num(a / b))
                }
                (Val::List(a), Val::Num(s)) => {
                    if s.abs() < 1e-12 {
                        return Err("Division by zero".into());
                    }
                    let mut out = Vec::with_capacity(a.len());
                    for x in a {
                        out.push(Val::Num(x.as_f64()? / s));
                    }
                    Ok(Val::List(out))
                }
                (a, b) => Err(format!("Cannot divide {} by {}", a.type_name(), b.type_name())),
            },
            BinOp::Rem => {
                let (a, b) = (l.as_f64()?, r.as_f64()?);
                if b.abs() < 1e-12 {
                    return Err("Modulo by zero".into());
                }
                Ok(Val::Num(a % b))
            }
            BinOp::And | BinOp::Or => unreachable!(),
        }
    }

    fn call_method(&mut self, recv: Val, method: &str, args: Vec<Val>) -> Result<Val, String> {
        match recv {
            Val::List(mut l) => match method {
                "len" => Ok(Val::Num(l.len() as f64)),
                "push" => {
                    if args.len() != 1 {
                        return Err("push takes 1 argument".into());
                    }
                    l.push(args.into_iter().next().unwrap());
                    Ok(Val::List(l))
                }
                other => Err(format!("Unknown list method '.{other}()'")),
            },
            Val::Map(m) => match method {
                "len" => Ok(Val::Num(m.len() as f64)),
                "has" => {
                    let k = args.first().ok_or("has(key) needs 1 argument")?.as_str()?;
                    Ok(Val::Bool(m.contains_key(k)))
                }
                other => Err(format!("Unknown map method '.{other}()'")),
            },
            Val::Mesh(mut m) => self.call_mesh_method(&mut m, method, args).map(|opt| opt.unwrap_or(Val::Mesh(m))),
            other => Err(format!("No method '.{method}()' on {}", other.type_name())),
        }
    }

    fn call_mesh_method(&mut self, m: &mut Mesh, method: &str, args: Vec<Val>) -> Result<Option<Val>, String> {
        match method {
            "translate" | "move" => {
                let d = parse_vec3_args(&args)?;
                *m = crate::modeling::transformed(m, Mat4::from_translation(d));
                Ok(None)
            }
            "rotate" => {
                let deg = parse_vec3_args(&args)?;
                let q = Quat::from_euler(
                    EulerRot::XYZ,
                    deg.x.to_radians(),
                    deg.y.to_radians(),
                    deg.z.to_radians(),
                );
                *m = crate::modeling::transformed(m, Mat4::from_quat(q));
                Ok(None)
            }
            "scale" => {
                let s = if args.len() == 1 {
                    match &args[0] {
                        Val::Num(n) => Vec3::splat(*n as f32),
                        Val::List(_) => args[0].as_vec3()?,
                        _ => return Err("scale takes (s) or (sx, sy, sz) or ([sx, sy, sz])".into()),
                    }
                } else {
                    parse_vec3_args(&args)?
                };
                *m = crate::modeling::transformed(m, Mat4::from_scale(s));
                Ok(None)
            }
            "merge" | "append" => {
                let other = args.first().ok_or("merge(other_mesh) needs 1 argument")?.as_mesh()?;
                crate::modeling::append(m, other);
                Ok(None)
            }
            "union" | "subtract" | "intersect" => {
                let other = args.first().ok_or("boolean op needs other_mesh")?.as_mesh()?;
                let op = BooleanOp::parse(method)?;
                *m = crate::modeling::boolean(m, Mat4::IDENTITY, other, Mat4::IDENTITY, op, [1.0, 1.0, 1.0])?;
                Ok(None)
            }
            "mirror" => {
                let ax = axis_index(args.first().map(|v| v.as_str()).transpose()?.unwrap_or("x"))?;
                let refl = crate::modeling::mirrored(m, ax);
                crate::modeling::append(m, &refl);
                ops::weld(m, 1e-4);
                Ok(None)
            }
            "bevel" | "bevel_edges" => {
                let width = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.03);
                let segs = args.get(1).map(|v| v.as_usize()).transpose()?.unwrap_or(1);
                let angle = args.get(2).map(|v| v.as_f32()).transpose()?.unwrap_or(30.0);
                ops::bevel_edges(m, width, segs, angle, false)?;
                Ok(None)
            }
            "solidify" => {
                let thickness = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.05);
                let offset = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(0.0);
                ops::solidify(m, thickness, offset, false)?;
                Ok(None)
            }
            "bisect" => {
                let pt = args.first().ok_or("bisect(point, normal, ...)")?.as_vec3()?;
                let n = args.get(1).ok_or("bisect(point, normal, ...)")?.as_vec3()?;
                let clear_in = args.get(2).map(|v| v.truthy()).unwrap_or(false);
                let clear_out = args.get(3).map(|v| v.truthy()).unwrap_or(true);
                let fill = args.get(4).map(|v| v.truthy()).unwrap_or(clear_in ^ clear_out);
                ops::bisect_mesh(m, pt, n, clear_in, clear_out, fill)?;
                Ok(None)
            }
            "subdivide_smooth" => {
                let levels = args.first().map(|v| v.as_usize()).transpose()?.unwrap_or(1);
                ops::subdivide_smooth(m, levels)?;
                Ok(None)
            }
            "smooth" => {
                let strength = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.5);
                let iters = args.get(1).map(|v| v.as_usize()).transpose()?.unwrap_or(2);
                ops::smooth_vertices(m, strength, iters);
                Ok(None)
            }
            "decimate" => {
                let ratio = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.5);
                ops::decimate(m, ratio);
                Ok(None)
            }
            "weld" => {
                let tol = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(1e-4);
                ops::weld(m, tol);
                Ok(None)
            }
            "bend" => {
                let ax = axis_index(args.first().map(|v| v.as_str()).transpose()?.unwrap_or("y"))?;
                let deg = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(45.0);
                let tw = match args.get(2) {
                    Some(v) => axis_index(v.as_str()?)?,
                    None => (ax + 1) % 3,
                };
                ops::deform(m, ax, Deform::Bend { angle_deg: deg, toward: tw })?;
                Ok(None)
            }
            "twist" => {
                let ax = axis_index(args.first().map(|v| v.as_str()).transpose()?.unwrap_or("y"))?;
                let deg = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(45.0);
                ops::deform(m, ax, Deform::Twist { angle_deg: deg })?;
                Ok(None)
            }
            "taper" => {
                let ax = axis_index(args.first().map(|v| v.as_str()).transpose()?.unwrap_or("y"))?;
                let factor = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(0.5);
                ops::deform(m, ax, Deform::Taper { factor })?;
                Ok(None)
            }
            "displace" => {
                let amp = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.1);
                let freq = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(2.0);
                let octs = args.get(2).map(|v| v.as_usize()).transpose()?.unwrap_or(3);
                let seed = args.get(3).map(|v| v.as_usize()).transpose()?.unwrap_or(1) as u64;
                ops::deform(m, 1, Deform::Displace { amplitude: amp, frequency: freq, octaves: octs, seed })?;
                Ok(None)
            }
            "paint" => {
                let c = parse_vec3_args(&args)?;
                let col = [c.x.clamp(0.0, 1.0), c.y.clamp(0.0, 1.0), c.z.clamp(0.0, 1.0)];
                m.colors = vec![col; m.positions.len()].into();
                m.bump_version();
                Ok(None)
            }
            "bounds" => {
                let (lo, hi) = m.bounds();
                let mut map = BTreeMap::new();
                map.insert("min".into(), vec3_val(lo));
                map.insert("max".into(), vec3_val(hi));
                map.insert("size".into(), vec3_val(hi - lo));
                map.insert("center".into(), vec3_val((lo + hi) * 0.5));
                Ok(Some(Val::Map(map)))
            }
            other => Err(format!("Unknown mesh method '.{other}()'")),
        }
    }

    fn call_func(&mut self, name: &str, args: Vec<Val>) -> Result<Val, String> {
        // User-defined function first.
        if let Some(uf) = self.funcs.get(name).cloned() {
            if self.depth >= MAX_CALL_DEPTH {
                return Err(format!("Recursion limit ({MAX_CALL_DEPTH}) exceeded in '{name}'"));
            }
            if args.len() != uf.params.len() {
                return Err(format!(
                    "Function '{name}' expects {} argument(s), got {}",
                    uf.params.len(),
                    args.len()
                ));
            }
            self.depth += 1;
            self.scopes.push(BTreeMap::new());
            for (p, v) in uf.params.into_iter().zip(args) {
                self.define_var(p, v);
            }
            let res = self.exec_block(&uf.body);
            self.scopes.pop();
            self.depth -= 1;
            return match res? {
                Flow::Return(v) | Flow::None(v) => Ok(v),
                Flow::Break | Flow::Continue => Ok(Val::Null),
            };
        }

        match name {
            // Parameter lookup with fallback default
            "param" => {
                let key = args.first().ok_or("param(key, default)")?.as_str()?;
                let default = args.get(1).cloned().unwrap_or(Val::Null);
                Ok(self.params.get(key).cloned().unwrap_or(default))
            }
            "log" | "print" => {
                let line: Vec<String> = args.iter().map(Val::to_display).collect();
                self.logs.push(line.join(" "));
                Ok(Val::Null)
            }
            "len" => match args.first() {
                Some(Val::List(l)) => Ok(Val::Num(l.len() as f64)),
                Some(Val::Map(m)) => Ok(Val::Num(m.len() as f64)),
                Some(Val::Str(s)) => Ok(Val::Num(s.len() as f64)),
                _ => Err("len(x) expects a list, map or string".into()),
            },

            // Math
            "sin" => Ok(Val::Num(args.first().ok_or("sin(x)")?.as_f64()?.sin())),
            "cos" => Ok(Val::Num(args.first().ok_or("cos(x)")?.as_f64()?.cos())),
            "tan" => Ok(Val::Num(args.first().ok_or("tan(x)")?.as_f64()?.tan())),
            "asin" => Ok(Val::Num(args.first().ok_or("asin(x)")?.as_f64()?.asin())),
            "acos" => Ok(Val::Num(args.first().ok_or("acos(x)")?.as_f64()?.acos())),
            "atan" => Ok(Val::Num(args.first().ok_or("atan(x)")?.as_f64()?.atan())),
            "atan2" => Ok(Val::Num(
                args.first().ok_or("atan2(y, x)")?.as_f64()?.atan2(args.get(1).ok_or("atan2(y, x)")?.as_f64()?),
            )),
            "sqrt" => Ok(Val::Num(args.first().ok_or("sqrt(x)")?.as_f64()?.sqrt())),
            "pow" => Ok(Val::Num(
                args.first().ok_or("pow(a, b)")?.as_f64()?.powf(args.get(1).ok_or("pow(a, b)")?.as_f64()?),
            )),
            "abs" => Ok(Val::Num(args.first().ok_or("abs(x)")?.as_f64()?.abs())),
            "floor" => Ok(Val::Num(args.first().ok_or("floor(x)")?.as_f64()?.floor())),
            "ceil" => Ok(Val::Num(args.first().ok_or("ceil(x)")?.as_f64()?.ceil())),
            "round" => Ok(Val::Num(args.first().ok_or("round(x)")?.as_f64()?.round())),
            "deg" => Ok(Val::Num(args.first().ok_or("deg(rad)")?.as_f64()?.to_degrees())),
            "rad" => Ok(Val::Num(args.first().ok_or("rad(deg)")?.as_f64()?.to_radians())),
            "min" => Ok(Val::Num(
                args.first().ok_or("min(a, b)")?.as_f64()?.min(args.get(1).ok_or("min(a, b)")?.as_f64()?),
            )),
            "max" => Ok(Val::Num(
                args.first().ok_or("max(a, b)")?.as_f64()?.max(args.get(1).ok_or("max(a, b)")?.as_f64()?),
            )),
            "clamp" => {
                let x = args.first().ok_or("clamp(x, lo, hi)")?.as_f64()?;
                let lo = args.get(1).ok_or("clamp(x, lo, hi)")?.as_f64()?;
                let hi = args.get(2).ok_or("clamp(x, lo, hi)")?.as_f64()?;
                Ok(Val::Num(x.clamp(lo, hi)))
            }
            "lerp" => {
                let a = args.first().ok_or("lerp(a, b, t)")?.as_f64()?;
                let b = args.get(1).ok_or("lerp(a, b, t)")?.as_f64()?;
                let t = args.get(2).ok_or("lerp(a, b, t)")?.as_f64()?;
                Ok(Val::Num(a + (b - a) * t))
            }
            "noise3d" => {
                let x = args.first().ok_or("noise3d(x, y, z, octaves?, seed?)")?.as_f32()?;
                let y = args.get(1).ok_or("noise3d(x, y, z)")?.as_f32()?;
                let z = args.get(2).ok_or("noise3d(x, y, z)")?.as_f32()?;
                let octs = args.get(3).map(|v| v.as_usize()).transpose()?.unwrap_or(3);
                let seed = args.get(4).map(|v| v.as_usize()).transpose()?.unwrap_or(1) as u64;
                Ok(Val::Num(ops::fbm_noise_3d(Vec3::new(x, y, z), octs, seed) as f64))
            }
            "rand" => {
                let s = args.first().map(|v| v.as_f64()).transpose()?.unwrap_or(1.0);
                let mut rng = ops::Rng::new(s.to_bits() ^ 0xA5A5_1234_5678_9ABC);
                Ok(Val::Num(rng.next_f32() as f64))
            }

            // Vectors
            "vec2" => Ok(Val::List(vec![
                Val::Num(args.first().ok_or("vec2(x, y)")?.as_f64()?),
                Val::Num(args.get(1).ok_or("vec2(x, y)")?.as_f64()?),
            ])),
            "vec3" => Ok(Val::List(vec![
                Val::Num(args.first().ok_or("vec3(x, y, z)")?.as_f64()?),
                Val::Num(args.get(1).ok_or("vec3(x, y, z)")?.as_f64()?),
                Val::Num(args.get(2).ok_or("vec3(x, y, z)")?.as_f64()?),
            ])),
            "dot" => {
                let a = args.first().ok_or("dot(a, b)")?.as_vec3()?;
                let b = args.get(1).ok_or("dot(a, b)")?.as_vec3()?;
                Ok(Val::Num(a.dot(b) as f64))
            }
            "cross" => {
                let a = args.first().ok_or("cross(a, b)")?.as_vec3()?;
                let b = args.get(1).ok_or("cross(a, b)")?.as_vec3()?;
                Ok(vec3_val(a.cross(b)))
            }
            "norm" => {
                let a = args.first().ok_or("norm(v)")?.as_vec3()?;
                Ok(vec3_val(a.normalize_or_zero()))
            }
            "dist" => {
                let a = args.first().ok_or("dist(a, b)")?.as_vec3()?;
                let b = args.get(1).ok_or("dist(a, b)")?.as_vec3()?;
                Ok(Val::Num(a.distance(b) as f64))
            }

            // 2D Profile Shapes & Splines
            "circle_points" => {
                let r = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.5);
                let segs = args.get(1).map(|v| v.as_usize()).transpose()?.unwrap_or(24);
                let pts = sample_2d_shape(&json!({"type": "circle", "radius": r, "segments": segs}))?;
                Ok(pts2_val(&pts))
            }
            "rounded_rect_points" => {
                let w = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(1.0);
                let h = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(1.0);
                let r = args.get(2).map(|v| v.as_f32()).transpose()?.unwrap_or(0.1);
                let segs = args.get(3).map(|v| v.as_usize()).transpose()?.unwrap_or(5);
                let pts = sample_2d_shape(&json!({"type": "rounded_rect", "width": w, "height": h, "radius": r, "corner_segments": segs}))?;
                Ok(pts2_val(&pts))
            }
            "star_points" => {
                let n = args.first().map(|v| v.as_usize()).transpose()?.unwrap_or(5);
                let r_out = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(0.5);
                let r_in = args.get(2).map(|v| v.as_f32()).transpose()?.unwrap_or(r_out * 0.45);
                let pts = sample_2d_shape(&json!({"type": "star", "points": n, "outer_radius": r_out, "inner_radius": r_in}))?;
                Ok(pts2_val(&pts))
            }
            "gear_points" => {
                let teeth = args.first().map(|v| v.as_usize()).transpose()?.unwrap_or(12);
                let r_out = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(0.5);
                let r_in = args.get(2).map(|v| v.as_f32()).transpose()?.unwrap_or(r_out * 0.8);
                let pts = sample_2d_shape(&json!({"type": "gear", "teeth": teeth, "outer_radius": r_out, "inner_radius": r_in}))?;
                Ok(pts2_val(&pts))
            }
            "arch_points" => {
                let w = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(1.0);
                let h = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(1.5);
                let ah = args.get(2).map(|v| v.as_f32()).transpose()?.unwrap_or(w * 0.5);
                let segs = args.get(3).map(|v| v.as_usize()).transpose()?.unwrap_or(12);
                let pts = sample_2d_shape(&json!({"type": "arch", "width": w, "height": h, "arch_height": ah, "segments": segs}))?;
                Ok(pts2_val(&pts))
            }
            "sample_spline" | "sample_bezier" => {
                let mode = if name == "sample_spline" { CurveMode::CatmullRom } else { CurveMode::Bezier };
                let pts_val = args.first().ok_or("sample_spline(points, steps?, closed?)")?;
                let steps = args.get(1).map(|v| v.as_usize()).transpose()?.unwrap_or(8);
                let closed = args.get(2).map(|v| v.truthy()).unwrap_or(false);
                let Val::List(items) = pts_val else {
                    return Err("points must be a list".into());
                };
                let is_3d = items.first().is_some_and(|v| matches!(v, Val::List(inner) if inner.len() >= 3));
                if is_3d {
                    let pts = pts_val.as_points3()?;
                    let sampled = sample_curve_3d(&pts, mode, steps, closed)?;
                    Ok(Val::List(sampled.into_iter().map(vec3_val).collect()))
                } else {
                    let pts = pts_val.as_points2()?;
                    let sampled = sample_curve_2d(&pts, mode, steps, closed)?;
                    Ok(pts2_val(&sampled))
                }
            }

            // Geometry constructors
            "cube" => {
                let s = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(1.0);
                Ok(Val::Mesh(Mesh::cube(s)))
            }
            "box" => {
                let sx = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(1.0);
                let sy = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(sx);
                let sz = args.get(2).map(|v| v.as_f32()).transpose()?.unwrap_or(sx);
                Ok(Val::Mesh(crate::modeling::transformed(&Mesh::cube(1.0), Mat4::from_scale(Vec3::new(sx, sy, sz)))))
            }
            "sphere" => {
                let r = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.5);
                let rings = args.get(1).map(|v| v.as_usize()).transpose()?.unwrap_or(12).clamp(4, 64);
                let segs = args.get(2).map(|v| v.as_usize()).transpose()?.unwrap_or(18).clamp(6, 96);
                Ok(Val::Mesh(Mesh::sphere(r, rings, segs)))
            }
            "cylinder" => {
                let r = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.5);
                let h = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(1.0);
                let segs = args.get(2).map(|v| v.as_usize()).transpose()?.unwrap_or(16).clamp(3, 96);
                Ok(Val::Mesh(Mesh::cylinder(r, h, segs)))
            }
            "cone" => {
                let rb = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.5).max(0.0);
                let rt = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(0.0).max(0.0);
                let h = args.get(2).map(|v| v.as_f32()).transpose()?.unwrap_or(1.0);
                let segs = args.get(3).map(|v| v.as_usize()).transpose()?.unwrap_or(16).clamp(3, 96);
                let profile = [Vec2::new(rb, -h * 0.5), Vec2::new(rt, h * 0.5)];
                Ok(Val::Mesh(crate::modeling::lathe(&profile, segs, 360.0, true, [1.0; 3])?))
            }
            "plane" => {
                let s = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(2.0);
                let sub = args.get(1).map(|v| v.as_usize()).transpose()?.unwrap_or(1).clamp(1, 64);
                Ok(Val::Mesh(Mesh::plane(s, sub)))
            }
            "torus" => {
                let maj = args.first().map(|v| v.as_f32()).transpose()?.unwrap_or(0.6);
                let min = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(0.2);
                let maj_s = args.get(2).map(|v| v.as_usize()).transpose()?.unwrap_or(20).clamp(6, 96);
                let min_s = args.get(3).map(|v| v.as_usize()).transpose()?.unwrap_or(12).clamp(3, 48);
                Ok(Val::Mesh(Mesh::torus(maj, min, maj_s, min_s)))
            }
            "extrude" => {
                let profile = args.first().ok_or("extrude(profile, height, opts?)")?.as_points2()?;
                let height = args.get(1).map(|v| v.as_f32()).transpose()?.unwrap_or(1.0);
                let opts = match args.get(2) {
                    Some(Val::Map(m)) => Some(m),
                    _ => None,
                };
                let holes: Vec<Vec<Vec2>> = match opts.and_then(|o| o.get("holes")) {
                    Some(Val::List(hs)) => hs.iter().map(Val::as_points2).collect::<Result<_, _>>()?,
                    _ => Vec::new(),
                };
                let top_scale = map_f32(opts, "top_scale", 1.0);
                let twist_deg = map_f32(opts, "twist_deg", 0.0);
                let segments = map_usize(opts, "segments", if twist_deg.abs() > 1e-3 { 16 } else { 1 });
                let cap = map_bool(opts, "cap", true);
                let bevel_size = map_f32(opts, "bevel_size", 0.0);
                let bevel_segments = map_usize(opts, "bevel_segments", 1);
                Ok(Val::Mesh(ops::extrude_profile_ex(
                    &profile,
                    &holes,
                    height,
                    top_scale,
                    twist_deg,
                    segments,
                    cap,
                    bevel_size,
                    bevel_segments,
                    [1.0; 3],
                )?))
            }
            "lathe" => {
                let profile = args.first().ok_or("lathe(profile, segments?, angle_deg?, cap?)")?.as_points2()?;
                let segs = args.get(1).map(|v| v.as_usize()).transpose()?.unwrap_or(24);
                let angle = args.get(2).map(|v| v.as_f32()).transpose()?.unwrap_or(360.0);
                let cap = args.get(3).map(|v| v.truthy()).unwrap_or(true);
                Ok(Val::Mesh(crate::modeling::lathe(&profile, segs, angle, cap, [1.0; 3])?))
            }
            "sweep" => {
                let path = args.first().ok_or("sweep(path, radius_or_profile, opts?)")?.as_points3()?;
                let opts = match args.get(2) {
                    Some(Val::Map(m)) => Some(m),
                    _ => None,
                };
                let section = match args.get(1) {
                    Some(Val::List(_)) => args[1].as_points2()?,
                    Some(Val::Num(r)) => {
                        let sides = map_usize(opts, "sides", 12);
                        crate::modeling::circle_section(*r as f32, sides)
                    }
                    _ => crate::modeling::circle_section(0.1, map_usize(opts, "sides", 12)),
                };
                let closed = map_bool(opts, "closed", false);
                let cap = map_bool(opts, "cap", true);
                let twist_deg = map_f32(opts, "twist_deg", 0.0);
                let end_scale = map_f32(opts, "end_scale", 1.0);
                let scale_curve: Vec<(f32, f32)> = match opts.and_then(|o| o.get("scale_curve")) {
                    Some(Val::List(l)) => l
                        .iter()
                        .filter_map(|p| p.as_vec2().ok().map(|v| (v.x, v.y)))
                        .collect(),
                    _ => Vec::new(),
                };
                Ok(Val::Mesh(crate::modeling::sweep_ex(
                    &path,
                    &section,
                    closed,
                    cap,
                    twist_deg,
                    end_scale,
                    &scale_curve,
                    [1.0; 3],
                )?))
            }
            "loft" => {
                let Val::List(sec_vals) = args.first().ok_or("loft(sections, cap?, closed?)")? else {
                    return Err("loft sections must be a list of 3D rings".into());
                };
                let mut sections: Vec<Vec<Vec3>> = sec_vals.iter().map(Val::as_points3).collect::<Result<_, _>>()?;
                if sections.len() >= 2 && sections.iter().any(|s| s.len() != sections[0].len()) {
                    let target = sections.iter().map(|s| s.len()).max().unwrap_or(8);
                    for s in &mut sections {
                        *s = resample_closed_ring_3d(s, target)?;
                    }
                }
                let cap = args.get(1).map(|v| v.truthy()).unwrap_or(true);
                let closed = args.get(2).map(|v| v.truthy()).unwrap_or(false);
                Ok(Val::Mesh(ops::loft(&sections, cap, closed, [1.0; 3])?))
            }
            "mesh_from" => {
                let verts = args.first().ok_or("mesh_from(vertices, faces)")?.as_points3()?;
                let Val::List(fvals) = args.get(1).ok_or("mesh_from(vertices, faces)")? else {
                    return Err("faces must be a list of index lists".into());
                };
                let mut faces = Vec::with_capacity(fvals.len());
                for fv in fvals {
                    let Val::List(indices) = fv else {
                        return Err("each face must be a list of vertex indices".into());
                    };
                    let mut f = Vec::with_capacity(indices.len());
                    for iv in indices {
                        let idx = iv.as_usize()?;
                        if idx >= verts.len() {
                            return Err(format!("face vertex index {idx} out of range"));
                        }
                        f.push(idx);
                    }
                    if f.len() >= 3 {
                        faces.push(f);
                    }
                }
                let mut mesh = Mesh::new(verts, faces);
                mesh.recalculate_normals();
                Ok(Val::Mesh(mesh))
            }

            // Emit a part into the scene
            "emit" => {
                if args.len() < 2 {
                    return Err("emit(name, mesh, opts?) requires at least name and mesh".into());
                }
                if self.parts.len() >= MAX_EMITTED_PARTS {
                    return Err(format!("Script cannot emit more than {MAX_EMITTED_PARTS} parts"));
                }
                let part_name = args[0].as_str()?.to_string();
                let mesh = args[1].clone().into_mesh()?;
                let tris = crate::agent_tools::triangle_count(&mesh);
                if self.total_triangles + tris > MAX_TOTAL_TRIANGLES {
                    return Err(format!(
                        "Script exceeded total triangle budget ({MAX_TOTAL_TRIANGLES}); lower segment counts or loop iterations"
                    ));
                }
                self.total_triangles += tris;
                let opts = match args.get(2) {
                    Some(Val::Map(m)) => Some(m),
                    _ => None,
                };
                let color = opts
                    .and_then(|o| o.get("color"))
                    .and_then(|v| v.as_vec3().ok())
                    .map(|v| [v.x.clamp(0.0, 1.0), v.y.clamp(0.0, 1.0), v.z.clamp(0.0, 1.0)])
                    .unwrap_or([0.78, 0.80, 0.85]);
                let position = opts
                    .and_then(|o| o.get("position"))
                    .and_then(|v| v.as_vec3().ok())
                    .unwrap_or(Vec3::ZERO);
                let rotation_deg = opts
                    .and_then(|o| o.get("rotation_deg"))
                    .and_then(|v| v.as_vec3().ok())
                    .unwrap_or(Vec3::ZERO);
                let scale = opts
                    .and_then(|o| o.get("scale"))
                    .and_then(|v| v.as_vec3().ok())
                    .unwrap_or(Vec3::ONE);
                self.parts.push(ScriptPart {
                    name: part_name,
                    mesh,
                    color,
                    roughness: opts.and_then(|o| o.get("roughness")).and_then(|v| v.as_f32().ok()),
                    metallic: opts.and_then(|o| o.get("metallic")).and_then(|v| v.as_f32().ok()),
                    flat_shading: opts.and_then(|o| o.get("flat_shading")).map(Val::truthy),
                    position,
                    rotation_deg,
                    scale,
                });
                Ok(Val::Null)
            }

            other => Err(format!("Unknown function '{other}'")),
        }
    }
}

impl Clone for UserFn {
    fn clone(&self) -> Self {
        Self {
            params: self.params.clone(),
            body: self.body.clone(),
        }
    }
}

fn parse_vec3_args(args: &[Val]) -> Result<Vec3, String> {
    if args.len() == 1 {
        args[0].as_vec3()
    } else if args.len() >= 3 {
        Ok(Vec3::new(args[0].as_f32()?, args[1].as_f32()?, args[2].as_f32()?))
    } else {
        Err("Expected (x, y, z) or ([x, y, z])".into())
    }
}

fn vec3_val(v: Vec3) -> Val {
    Val::List(vec![Val::Num(v.x as f64), Val::Num(v.y as f64), Val::Num(v.z as f64)])
}

fn pts2_val(pts: &[Vec2]) -> Val {
    Val::List(
        pts.iter()
            .map(|p| Val::List(vec![Val::Num(p.x as f64), Val::Num(p.y as f64)]))
            .collect(),
    )
}

fn map_f32(m: Option<&BTreeMap<String, Val>>, key: &str, default: f32) -> f32 {
    m.and_then(|o| o.get(key)).and_then(|v| v.as_f32().ok()).unwrap_or(default)
}

fn map_usize(m: Option<&BTreeMap<String, Val>>, key: &str, default: usize) -> usize {
    m.and_then(|o| o.get(key)).and_then(|v| v.as_usize().ok()).unwrap_or(default)
}

fn map_bool(m: Option<&BTreeMap<String, Val>>, key: &str, default: bool) -> bool {
    m.and_then(|o| o.get(key)).map(Val::truthy).unwrap_or(default)
}

/// Compile and execute a geometry script with the given `params` JSON object.
pub fn run_script(code: &str, params: &Value) -> Result<ScriptOutput, String> {
    let toks = lex(code)?;
    let mut parser = Parser { toks, pos: 0 };
    let program = parser.parse_program()?;
    let mut vm = Vm::new(params);
    let mut last_val = Val::Null;
    for stmt in &program {
        match vm.exec_stmt(stmt)? {
            Flow::None(v) => last_val = v,
            Flow::Return(v) => {
                last_val = v;
                break;
            }
            Flow::Break | Flow::Continue => {
                return Err("'break'/'continue' cannot be used outside a loop".into());
            }
        }
    }
    let return_mesh = match last_val {
        Val::Mesh(m) => {
            let tris = crate::agent_tools::triangle_count(&m);
            if vm.total_triangles + tris > MAX_TOTAL_TRIANGLES {
                return Err(format!("Script exceeded total triangle budget ({MAX_TOTAL_TRIANGLES})"));
            }
            Some(m)
        }
        _ => None,
    };
    Ok(ScriptOutput {
        parts: vm.parts,
        return_mesh,
        logs: vm.logs,
        steps_used: vm.steps,
    })
}

/// Run a script expecting a single `Mesh` result (used by `PartRecipe::Script`).
pub fn eval_single_mesh_script(code: &str, params: &Value) -> Result<Mesh, String> {
    let out = run_script(code, params)?;
    if let Some(m) = out.return_mesh {
        return Ok(m);
    }
    if out.parts.len() == 1 {
        return Ok(out.parts.into_iter().next().unwrap().mesh);
    }
    if out.parts.is_empty() {
        return Err("Parametric script must return a Mesh or emit a part".into());
    }
    // Combine emitted parts into one mesh when evaluated as a single-part recipe.
    let mut combined = Mesh::default();
    for p in out.parts {
        let m = Mat4::from_scale_rotation_translation(
            p.scale,
            Quat::from_euler(
                EulerRot::XYZ,
                p.rotation_deg.x.to_radians(),
                p.rotation_deg.y.to_radians(),
                p.rotation_deg.z.to_radians(),
            ),
            p.position,
        );
        let mut part_mesh = crate::modeling::transformed(&p.mesh, m);
        part_mesh.colors = vec![p.color; part_mesh.positions.len()].into();
        crate::modeling::append(&mut combined, &part_mesh);
    }
    combined.recalculate_normals();
    combined.bump_version();
    Ok(combined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modeling_ops::check_mesh;

    #[test]
    fn spiral_staircase_script_builds_watertight_parametric_parts() {
        let code = r#"
            let steps = param("steps", 8);
            let radius = param("radius", 1.2);
            let rise = param("rise", 0.22);

            let pole = cylinder(0.12, steps * rise + 0.4, 12)
                .translate(0, (steps * rise) * 0.5, 0);
            emit("Stair/Pole", pole, { color: [0.3, 0.3, 0.35], metallic: 0.7 });

            let rail_pts = [];
            for i in 0..steps {
                let a = i * 28.0;
                let rad_a = rad(a);
                let y = (i + 0.5) * rise;
                let tread = box(radius, 0.06, 0.35)
                    .bevel(0.01, 1, 35)
                    .translate(radius * 0.5, y, 0)
                    .rotate(0, a, 0);
                emit("Stair/Step " + i, tread, { color: [0.65, 0.45, 0.25] });
                rail_pts.push([cos(rad_a) * radius, y + 0.9, -sin(rad_a) * radius]);
            }
            let smooth_path = sample_spline(rail_pts, 4, false);
            let handrail = sweep(smooth_path, 0.04, { sides: 8 });
            emit("Stair/Handrail", handrail, { color: [0.25, 0.25, 0.28] });
        "#;

        let out = run_script(code, &json!({"steps": 6, "radius": 1.0})).unwrap();
        assert_eq!(out.parts.len(), 8); // pole + 6 steps + handrail
        for p in &out.parts {
            let r = check_mesh(&p.mesh);
            assert!(r.watertight && !r.inside_out, "{} not watertight: {r:?}", p.name);
        }
    }

    #[test]
    fn single_mesh_script_supports_functions_booleans_and_return() {
        let code = r#"
            fn lug(x) {
                return cylinder(0.2, 0.2, 12).translate(x, 0.1, 0);
            }
            let w = param("width", 2.0);
            let plate = extrude(rounded_rect_points(w, 1.0, 0.15, 4), 0.2, {
                holes: [circle_points(0.2, 12)],
                bevel_size: 0.02,
                bevel_segments: 1
            });
            let result = plate.merge(lug(-w * 0.4)).merge(lug(w * 0.4));
            return result;
        "#;
        let m1 = eval_single_mesh_script(code, &json!({"width": 2.0})).unwrap();
        let m2 = eval_single_mesh_script(code, &json!({"width": 4.0})).unwrap();
        assert!(check_mesh(&m1).watertight);
        let (lo1, hi1) = m1.bounds();
        let (lo2, hi2) = m2.bounds();
        assert!((hi2.x - lo2.x) > (hi1.x - lo1.x) + 1.5);
    }

    #[test]
    fn infinite_loop_is_stopped_by_sandbox_step_limit() {
        let err = run_script("let i = 0; while true { i += 1; }", &json!({})).unwrap_err();
        assert!(err.contains("execution limit"), "{err}");
    }
}
