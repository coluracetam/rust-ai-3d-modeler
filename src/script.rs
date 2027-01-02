//! Geometry scripts: a small language for parts that are easier to describe with loops and
//! formulas than with one tool call each (`run_geometry_script`, `PartRecipe::Script`).
//!
//! A script can only work out numbers and meshes: it has no access to files, the network or the
//! scene. It makes shapes with the generators and modifiers of the tools, so they take the same
//! options and have the same checks. `syntax` reads it, this file runs it, and `functions` is what
//! it can call.
use crate::groups;
use crate::history::UndoHistory;
use crate::ipc::{IpcResponse, change_look, parse_vec3};
use crate::mesh::Mesh;
use crate::modeling;
use crate::modeling_ops::Rng;
use crate::parametric;
use crate::scene::{Scene, Transform};
use crate::tool_check::closest;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};
use syntax::{Block, Expr, Function, Kind};

mod functions;
mod syntax;
#[cfg(test)]
mod tests;

/// What one script can do. Everything that takes time or memory counts as steps, such as the items
/// of a list that is copied and the faces of a mesh that is made.
const MAX_STEPS: u64 = 5_000_000;
const MAX_TIME: Duration = Duration::from_secs(30);
const MAX_CALLS: usize = 48;
/// How deep lists can be inside each other.
const MAX_NESTING: usize = 32;
const MAX_PARTS: usize = 512;
const MAX_TRIANGLES: usize = 300_000;
const MAX_LOG: usize = 100;
/// For the calls inside calls that the limits allow. Only what is used of it is taken.
const STACK: usize = 256 << 20;

type Res<T> = Result<T, String>;

#[derive(Clone)]
enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Text(Rc<str>),
    List(Rc<Vec<Val>>),
    Map(Rc<BTreeMap<String, Val>>),
    Mesh(Rc<Mesh>),
}

impl Val {
    fn from_json(value: &Value) -> Self {
        match value {
            Value::Null => Val::Null,
            Value::Bool(b) => Val::Bool(*b),
            Value::Number(n) => Val::Num(n.as_f64().unwrap_or(0.0)),
            Value::String(text) => Val::Text(text.as_str().into()),
            Value::Array(items) => Val::list(items.iter().map(Val::from_json)),
            Value::Object(map) => Val::Map(Rc::new(map.iter().map(|(k, v)| (k.clone(), Val::from_json(v))).collect())),
        }
    }

    /// For the arguments of tools.
    fn to_json(&self) -> Res<Value> {
        Ok(match self {
            Val::Null => Value::Null,
            Val::Bool(b) => json!(b),
            Val::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => json!(*n as i64),
            Val::Num(n) => json!(n),
            Val::Text(text) => json!(**text),
            Val::List(items) => items.iter().map(Val::to_json).collect::<Res<_>>()?,
            Val::Map(map) => map.iter().map(|(k, v)| Ok((k.clone(), v.to_json()?))).collect::<Res<Map<_, _>>>()?.into(),
            Val::Mesh(_) => return Err("A mesh cannot be one of the options".into()),
        })
    }

    fn list(items: impl IntoIterator<Item = Val>) -> Self {
        Val::List(Rc::new(items.into_iter().collect()))
    }

    fn truthy(&self) -> bool {
        match self {
            Val::Null => false,
            Val::Bool(b) => *b,
            Val::Num(n) => *n != 0.0,
            Val::Text(text) => !text.is_empty(),
            Val::List(items) => !items.is_empty(),
            Val::Map(map) => !map.is_empty(),
            Val::Mesh(_) => true,
        }
    }

    /// The numbers of a vector, which is a list of nothing but numbers.
    fn numbers(&self) -> Option<Vec<f64>> {
        let Val::List(items) = self else { return None };
        items.iter().map(|item| if let Val::Num(n) = item { Some(*n) } else { None }).collect()
    }

    fn what(&self) -> String {
        match self {
            Val::Null => "null".into(),
            Val::Bool(b) => b.to_string(),
            Val::Num(_) => format!("the number {}", self.show()),
            Val::Text(text) => format!("the text \"{}\"", text.chars().take(40).collect::<String>()),
            Val::List(items) => format!("a list of {}", items.len()),
            Val::Map(_) => "a map".into(),
            Val::Mesh(_) => "a mesh".into(),
        }
    }

    fn show(&self) -> String {
        match self {
            Val::Null => "null".into(),
            Val::Bool(b) => b.to_string(),
            Val::Num(n) => {
                let text = format!("{n:.4}");
                let text = text.trim_end_matches('0').trim_end_matches('.');
                if text == "-0" { "0".into() } else { text.into() }
            }
            Val::Text(text) => text.to_string(),
            Val::List(items) => format!("[{}]", items.iter().map(Val::show).collect::<Vec<_>>().join(", ")),
            Val::Map(map) => {
                format!("{{{}}}", map.iter().map(|(k, v)| format!("{k}: {}", v.show())).collect::<Vec<_>>().join(", "))
            }
            Val::Mesh(mesh) => format!("mesh of {} faces", mesh.faces.len()),
        }
    }
}

fn same(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Null, Val::Null) => true,
        (Val::Bool(a), Val::Bool(b)) => a == b,
        (Val::Num(a), Val::Num(b)) => (a - b).abs() < 1e-9,
        (Val::Text(a), Val::Text(b)) => a == b,
        (Val::List(a), Val::List(b)) => a.len() == b.len() && a.iter().zip(&**b).all(|(a, b)| same(a, b)),
        (Val::Map(a), Val::Map(b)) => {
            a.len() == b.len() && a.iter().zip(&**b).all(|((k, a), (l, b))| k == l && same(a, b))
        }
        (Val::Mesh(a), Val::Mesh(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

/// How much of what a script may do is used up.
struct Budget {
    steps: u64,
    until: Instant,
}

impl Budget {
    fn spend(&mut self, steps: usize) -> Res<()> {
        let before = self.steps >> 12;
        self.steps += steps as u64;
        if self.steps > MAX_STEPS {
            return Err("The script does too much. Look for a loop that does not end, or use fewer and simpler meshes".into());
        }
        if self.steps >> 12 != before && Instant::now() > self.until {
            return Err(format!("The script takes longer than {} seconds", MAX_TIME.as_secs()));
        }
        Ok(())
    }

    /// Counts everything in a value, and refuses lists that are too deep inside each other.
    fn walk(&mut self, value: &Val, depth: usize) -> Res<()> {
        if depth > MAX_NESTING {
            return Err(format!("More than {MAX_NESTING} lists are inside each other"));
        }
        let (count, inner): (usize, &mut dyn Iterator<Item = &Val>) = match value {
            Val::List(items) => (items.len(), &mut items.iter()),
            Val::Map(map) => (map.len(), &mut map.values()),
            Val::Text(text) => return self.spend(text.len() / 16),
            _ => return Ok(()),
        };
        self.spend(count)?;
        for item in inner.filter(|item| matches!(item, Val::List(_) | Val::Map(_))) {
            self.walk(item, depth + 1)?;
        }
        Ok(())
    }
}

enum Flow {
    /// On to the next step, with the value of this one.
    Next(Val),
    Return(Val),
    Break,
    Continue,
}

enum Key {
    Index(f64),
    Field(Rc<str>),
}

/// A part that a script emits.
struct Part {
    name: String,
    mesh: Mesh,
    transform: Transform,
    /// Arguments of `set_material`.
    look: Value,
}

struct Output {
    parts: Vec<Part>,
    returned: Option<Mesh>,
    log: Vec<String>,
}

struct Vm {
    vars: Vec<(Rc<str>, Val)>,
    /// Where the variables of the running function start. It sees these and the `globals` first ones.
    base: usize,
    globals: usize,
    /// How many blocks the running step is in.
    blocks: usize,
    functions: HashMap<Rc<str>, Rc<Function>>,
    params: Rc<BTreeMap<String, Val>>,
    budget: Budget,
    calls: usize,
    line: u32,
    random: Rng,
    parts: Vec<Part>,
    triangles: usize,
    log: Vec<String>,
}

impl Vm {
    fn run(&mut self, block: &Block) -> Res<Flow> {
        for (name, function) in &block.functions {
            self.functions.insert(name.clone(), function.clone());
        }
        let (mut last, mut line) = (Val::Null, self.line);
        for step in &block.steps {
            self.used(&last, line)?;
            (self.line, line) = (step.line, step.line);
            self.budget.spend(1)?;
            match self.step(&step.kind)? {
                Flow::Next(value) => last = value,
                other => return Ok(other),
            }
        }
        Ok(Flow::Next(last))
    }

    /// Refuses to lose a mesh: the methods make new ones and leave the old one as it was.
    fn used(&mut self, value: &Val, line: u32) -> Res<()> {
        if let Val::Mesh(_) = value {
            self.line = line;
            return Err("This makes a mesh that nothing uses. Keep it, as in m = m.translate(1, 0, 0), or emit it".into());
        }
        Ok(())
    }

    /// Runs a block with variables of its own.
    fn block(&mut self, block: &Block) -> Res<Flow> {
        let start = self.vars.len();
        self.blocks += 1;
        let flow = self.run(block)?;
        self.blocks -= 1;
        self.vars.truncate(start);
        Ok(flow)
    }

    /// Runs the body of a loop once. Returns how the loop ends, if it does.
    fn round(&mut self, name: Option<(&Rc<str>, Val)>, body: &Block) -> Res<Option<Flow>> {
        self.budget.spend(1)?;
        let (start, line) = (self.vars.len(), self.line);
        self.vars.extend(name.map(|(name, value)| (name.clone(), value)));
        let flow = self.block(body)?;
        self.vars.truncate(start);
        match flow {
            Flow::Next(value) => {
                let last = body.steps.last().map_or(line, |step| step.line);
                self.used(&value, last)?;
                self.line = line;
                Ok(None)
            }
            Flow::Continue => Ok(None),
            Flow::Break => Ok(Some(Flow::Next(Val::Null))),
            Flow::Return(value) => Ok(Some(Flow::Return(value))),
        }
    }

    fn step(&mut self, step: &Kind) -> Res<Flow> {
        match step {
            Kind::Let(name, value) => {
                let value = self.eval(value)?;
                self.vars.push((name.clone(), value));
                if self.blocks == 0 {
                    self.globals = self.vars.len();
                }
            }
            Kind::Assign(place, op, value) => {
                let mut value = self.eval(value)?;
                let (name, path) = self.place(place)?;
                if let Some(op) = op {
                    let old = std::mem::replace(self.at(&name, &path)?, Val::Null);
                    value = self.binary(op, old, value)?;
                }
                self.budget.walk(&value, path.len())?;
                *self.at(&name, &path)? = value;
            }
            Kind::If(condition, then, otherwise) => {
                let chosen = if self.eval(condition)?.truthy() { then } else { otherwise };
                return self.block(chosen);
            }
            Kind::For(name, from, None, body) => {
                let over = self.eval(from)?;
                let Val::List(items) = over else {
                    return Err(format!("`for` goes over a list or numbers such as 0..5, not over {}", over.what()));
                };
                for item in items.iter() {
                    if let Some(end) = self.round(Some((name, item.clone())), body)? {
                        return Ok(end);
                    }
                }
            }
            Kind::For(name, from, Some((to, with_last)), body) => {
                let (from, to) = (self.eval(from)?, self.eval(to)?);
                let (Val::Num(from), Val::Num(to)) = (&from, &to) else {
                    return Err(format!("`for` goes from a number to a number, not from {} to {}", from.what(), to.what()));
                };
                if from.fract() != 0.0 {
                    return Err(format!("`for` starts at a whole number, not at {from}"));
                }
                let mut i = *from;
                // A little less than a whole number is what sums of fractions give.
                while if *with_last { i <= to + 1e-9 } else { i < to - 1e-9 } {
                    if let Some(end) = self.round(Some((name, Val::Num(i))), body)? {
                        return Ok(end);
                    }
                    i += 1.0;
                }
            }
            Kind::While(condition, body) => {
                while self.eval(condition)?.truthy() {
                    if let Some(end) = self.round(None, body)? {
                        return Ok(end);
                    }
                }
            }
            Kind::Return(value) => {
                return Ok(Flow::Return(value.as_ref().map_or(Ok(Val::Null), |value| self.eval(value))?));
            }
            Kind::Break => return Ok(Flow::Break),
            Kind::Continue => return Ok(Flow::Continue),
            Kind::Expr(value) => return Ok(Flow::Next(self.eval(value)?)),
        }
        Ok(Flow::Next(Val::Null))
    }

    fn find(&self, name: &str) -> Res<usize> {
        let (own, globals) = (self.base..self.vars.len(), 0..self.globals.min(self.base));
        let seen = own.rev().chain(globals.rev());
        seen.into_iter().find(|&i| *self.vars[i].0 == *name).ok_or_else(|| {
            let names = self.vars[self.base..].iter().chain(&self.vars[..self.globals]).map(|(name, _)| &**name);
            match closest(name, names) {
                Some(near) => format!("There is no variable `{name}`; did you mean `{near}`?"),
                None => format!("There is no variable `{name}` here. Make it with let"),
            }
        })
    }

    /// Works out which place in a variable an expression names.
    fn place(&mut self, expr: &Expr) -> Res<(Rc<str>, Vec<Key>)> {
        match expr {
            Expr::Name(name) => Ok((name.clone(), Vec::new())),
            Expr::Field(of, field) => {
                let (name, mut path) = self.place(of)?;
                path.push(Key::Field(field.clone()));
                Ok((name, path))
            }
            Expr::Index(pair) => {
                let (name, mut path) = self.place(&pair.0)?;
                path.push(match self.eval(&pair.1)? {
                    Val::Num(n) => Key::Index(n),
                    Val::Text(text) => Key::Field(text),
                    other => return Err(format!("A place in a list is a number, not {}", other.what())),
                });
                Ok((name, path))
            }
            _ => Err("Only a variable, or a place in one, can be changed".into()),
        }
    }

    /// The value in a place, to change it. Lists that others use too are copied first.
    fn at(&mut self, name: &str, path: &[Key]) -> Res<&mut Val> {
        let found = self.find(name)?;
        let Self { vars, budget, .. } = self;
        let mut at = &mut vars[found].1;
        for key in path {
            at = match (at, key) {
                (Val::List(items), key) => {
                    let index = match key {
                        Key::Index(n) => index(*n, items.len())?,
                        Key::Field(field) => letter(field, items.len())?,
                    };
                    budget.spend(if Rc::strong_count(items) > 1 { items.len() } else { 0 })?;
                    &mut Rc::make_mut(items)[index]
                }
                (Val::Map(map), Key::Field(field)) => {
                    budget.spend(if Rc::strong_count(map) > 1 { map.len() } else { 0 })?;
                    Rc::make_mut(map).entry(field.to_string()).or_insert(Val::Null)
                }
                (other, _) => return Err(format!("{} has no places in it that can be set", other.what())),
            };
        }
        Ok(at)
    }

    fn eval(&mut self, expr: &Expr) -> Res<Val> {
        self.budget.spend(1)?;
        Ok(match expr {
            Expr::Null => Val::Null,
            Expr::Bool(b) => Val::Bool(*b),
            Expr::Num(n) => Val::Num(*n),
            Expr::Text(text) => Val::Text(text.clone()),
            Expr::Name(name) => self.vars[self.find(name)?].1.clone(),
            Expr::List(items) => {
                let list = Val::list(items.iter().map(|item| self.eval(item)).collect::<Res<Vec<_>>>()?);
                self.budget.walk(&list, 0)?;
                list
            }
            Expr::Map(items) => {
                let items = items.iter().map(|(key, value)| Ok((key.to_string(), self.eval(value)?)));
                let map = Val::Map(Rc::new(items.collect::<Res<_>>()?));
                self.budget.walk(&map, 0)?;
                map
            }
            Expr::Not(value) => Val::Bool(!self.eval(value)?.truthy()),
            Expr::Neg(value) => {
                let value = self.eval(value)?;
                self.binary("*", value, Val::Num(-1.0)).map_err(|_| "`-` needs a number or a vector after it".to_string())?
            }
            Expr::Binary(op @ ("&&" | "||"), pair) => {
                let first = self.eval(&pair.0)?.truthy();
                Val::Bool(if first == (*op == "||") { first } else { self.eval(&pair.1)?.truthy() })
            }
            Expr::Binary(op, pair) => {
                let (left, right) = (self.eval(&pair.0)?, self.eval(&pair.1)?);
                self.binary(op, left, right)?
            }
            Expr::Field(of, field) => match self.eval(of)? {
                Val::Map(map) => map.get(&**field).cloned().unwrap_or(Val::Null),
                Val::List(items) if **field == *"len" => Val::Num(items.len() as f64),
                Val::List(items) => items[letter(field, items.len())?].clone(),
                other => return Err(format!("{} has no `.{field}`", other.what())),
            },
            Expr::Index(pair) => match (self.eval(&pair.0)?, self.eval(&pair.1)?) {
                (Val::List(items), Val::Num(n)) => items[index(n, items.len())?].clone(),
                (Val::Map(map), Val::Text(key)) => map.get(&*key).cloned().unwrap_or(Val::Null),
                (of, key) => return Err(format!("{} has no place {}", of.what(), key.what())),
            },
            Expr::Call(line, name, args) => {
                let args = args.iter().map(|arg| self.eval(arg)).collect::<Res<Vec<_>>>()?;
                self.line = *line;
                let Some(function) = self.functions.get(name).cloned() else { return self.call(name, args) };
                let done = self.call_own(name, &function, args)?;
                self.line = *line;
                done
            }
            Expr::Method(line, of, name, args) if **name == *"push" && syntax::is_place(of) => {
                let [item] = &args[..] else { return Err("push(value) adds one value to a list".into()) };
                let item = self.eval(item)?;
                let (name, path) = self.place(of)?;
                self.line = *line;
                self.budget.walk(&item, path.len() + 1)?;
                let Val::List(items) = self.at(&name, &path)? else { return Err("push works on lists".into()) };
                let copied = if Rc::strong_count(items) > 1 { items.len() } else { 0 };
                Rc::make_mut(items).push(item);
                self.budget.spend(copied)?;
                Val::Null
            }
            Expr::Method(line, of, name, args) => {
                let of = self.eval(of)?;
                let args = args.iter().map(|arg| self.eval(arg)).collect::<Res<Vec<_>>>()?;
                self.line = *line;
                self.method(of, name, args)?
            }
        })
    }

    fn call_own(&mut self, name: &str, function: &Function, args: Vec<Val>) -> Res<Val> {
        if args.len() != function.params.len() {
            return Err(format!("{name}({}) takes {} values, got {}", function.params.join(", "), function.params.len(), args.len()));
        }
        if self.calls >= MAX_CALLS {
            return Err(format!("More than {MAX_CALLS} calls are inside each other; does `{name}` call itself without an end?"));
        }
        let (start, base) = (self.vars.len(), self.base);
        self.vars.extend(function.params.iter().cloned().zip(args));
        self.base = start;
        self.calls += 1;
        let flow = self.block(&function.body)?;
        self.calls -= 1;
        self.base = base;
        self.vars.truncate(start);
        match flow {
            Flow::Next(value) | Flow::Return(value) => Ok(value),
            Flow::Break | Flow::Continue => Err("break and continue only work inside a loop".into()),
        }
    }

    fn binary(&mut self, op: &str, left: Val, right: Val) -> Res<Val> {
        use Val::{List, Num, Text};
        let sum = |a: f64, b: f64| match op {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            "/" => a / b,
            _ => a.rem_euclid(b),
        };
        let number = |n: f64| match n.is_finite() {
            true => Ok(Num(n)),
            false => Err(format!("`{op}` gives no number here; it may divide by 0")),
        };
        let wrong = |left: &Val, right: &Val| Err(format!("`{op}` does not work on {} and {}", left.what(), right.what()));
        match (op, &left, &right) {
            ("==", ..) => return Ok(Val::Bool(self.same(&left, &right)?)),
            ("!=", ..) => return Ok(Val::Bool(!self.same(&left, &right)?)),
            ("<", Num(a), Num(b)) => return Ok(Val::Bool(a < b)),
            ("<=", Num(a), Num(b)) => return Ok(Val::Bool(a <= b)),
            (">", Num(a), Num(b)) => return Ok(Val::Bool(a > b)),
            (">=", Num(a), Num(b)) => return Ok(Val::Bool(a >= b)),
            ("<" | "<=" | ">" | ">=", ..) => return wrong(&left, &right),
            (_, Num(a), Num(b)) => return number(sum(*a, *b)),
            ("+", Text(_), _) | ("+", _, Text(_)) => {
                self.budget.walk(&left, 0)?;
                self.budget.walk(&right, 0)?;
                return Ok(Text(format!("{}{}", left.show(), right.show()).into()));
            }
            ("+", Val::Mesh(a), Val::Mesh(b)) => return self.merged(a, b),
            _ => {}
        }
        match (op, left.numbers(), right.numbers(), &left, &right) {
            // Vectors: one number at a time.
            ("+" | "-", Some(a), Some(b), ..) if a.len() == b.len() => {
                self.budget.spend(a.len())?;
                Ok(Val::list(a.iter().zip(&b).map(|(a, b)| number(sum(*a, *b))).collect::<Res<Vec<_>>>()?))
            }
            ("+", Some(a), Some(b), ..) if !a.is_empty() && !b.is_empty() => {
                Err(format!("`+` adds vectors of the same length, not {} and {} numbers. push adds to a list", a.len(), b.len()))
            }
            ("+", _, _, List(a), List(b)) => {
                self.budget.spend(a.len() + b.len())?;
                Ok(Val::list(a.iter().chain(b.iter()).cloned()))
            }
            ("*" | "/", Some(a), _, _, Num(b)) => {
                self.budget.spend(a.len())?;
                Ok(Val::list(a.iter().map(|a| number(sum(*a, *b))).collect::<Res<Vec<_>>>()?))
            }
            ("*", _, Some(b), Num(a), _) => {
                self.budget.spend(b.len())?;
                Ok(Val::list(b.iter().map(|b| number(a * b)).collect::<Res<Vec<_>>>()?))
            }
            _ => wrong(&left, &right),
        }
    }

    fn same(&mut self, a: &Val, b: &Val) -> Res<bool> {
        self.budget.walk(a, 0)?;
        Ok(same(a, b))
    }

    /// A mesh that was just made.
    fn made(&mut self, mesh: Mesh) -> Res<Val> {
        self.budget.spend(mesh.faces.len())?;
        if crate::agent_tools::triangle_count(&mesh) > MAX_TRIANGLES {
            return Err(format!("This mesh has more than {MAX_TRIANGLES} triangles; use fewer segments or copies"));
        }
        Ok(Val::Mesh(Rc::new(mesh)))
    }

    fn merged(&mut self, a: &Mesh, b: &Mesh) -> Res<Val> {
        self.budget.spend(a.faces.len() + b.faces.len())?;
        let mut mesh = a.clone();
        modeling::join(&mut mesh, b);
        self.made(mesh)
    }
}

/// The place of an item. From the end if negative.
fn index(n: f64, len: usize) -> Res<usize> {
    if n.fract() != 0.0 {
        return Err(format!("A place in a list is a whole number, not {n}; use floor or round"));
    }
    let at = if n < 0.0 { n + len as f64 } else { n };
    if at < 0.0 || at >= len as f64 {
        return Err(format!("A list of {len} has no place {n}; the first is 0"));
    }
    Ok(at as usize)
}

/// The place of `.x` and its like in a vector or colour.
fn letter(field: &str, len: usize) -> Res<usize> {
    let places = [["x", "r"], ["y", "g"], ["z", "b"]];
    let found = places.iter().position(|names| names.contains(&field)).filter(|&i| i < len);
    found.ok_or_else(|| format!("A list of {len} has no `.{field}`"))
}

/// Refuses parameters that the script never uses, which are mostly spelled wrong.
fn check_params(program: &syntax::Program, params: &Map<String, Value>) -> Res<()> {
    let unknown = params.keys().find(|key| !program.open_params && !program.words.contains(key.as_str()));
    unknown.map_or(Ok(()), |key| {
        let near = closest(key, program.words.iter().map(|word| &**word));
        let near = near.map_or(String::new(), |near| format!("; did you mean `{near}`?"));
        Err(format!("The script does not use the parameter `{key}`{near}"))
    })
}

fn run_script(code: &str, params: &Value) -> Res<Output> {
    let none = Map::new();
    let params = params.as_object().unwrap_or(&none);
    let run = || {
        let program = syntax::parse(code)?;
        check_params(&program, params)?;
        let params: Rc<BTreeMap<_, _>> = Rc::new(params.iter().map(|(k, v)| (k.clone(), Val::from_json(v))).collect());
        let vars = vec![
            ("PI".into(), Val::Num(std::f64::consts::PI)),
            ("TAU".into(), Val::Num(std::f64::consts::TAU)),
            ("params".into(), Val::Map(params.clone())),
        ];
        let mut vm = Vm {
            base: 0,
            globals: vars.len(),
            vars,
            blocks: 0,
            functions: HashMap::new(),
            params,
            budget: Budget { steps: 0, until: Instant::now() + MAX_TIME },
            calls: 0,
            line: 1,
            random: Rng::new(1),
            parts: Vec::new(),
            triangles: 0,
            log: Vec::new(),
        };
        let returned = match vm.run(&program.block) {
            Ok(Flow::Next(Val::Mesh(mesh)) | Flow::Return(Val::Mesh(mesh))) => Some((*mesh).clone()),
            Ok(Flow::Next(_) | Flow::Return(Val::Null)) => None,
            Ok(Flow::Return(other)) => {
                return Err(format!("Line {}: a script returns a mesh, not {}", vm.line, other.what()));
            }
            Ok(Flow::Break | Flow::Continue) => {
                return Err(format!("Line {}: break and continue only work inside a loop", vm.line));
            }
            Err(e) => return Err(format!("Line {}: {e}", vm.line)),
        };
        if vm.triangles + returned.as_ref().map_or(0, crate::agent_tools::triangle_count) > MAX_TRIANGLES {
            return Err(format!("The script makes more than {MAX_TRIANGLES} triangles in all; use fewer segments or parts"));
        }
        Ok(Output { parts: vm.parts, returned, log: vm.log })
    };
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, run).map_err(|e| e.to_string())?;
        thread.join().unwrap_or_else(|_| Err("The script was stopped by an error in the app. Try other values".into()))
    })
}

/// What can be refused without running the script.
pub fn check(code: &str, params: &Value) -> Result<(), String> {
    check_params(&syntax::parse(code)?, params.as_object().unwrap_or(&Map::new()))
}

/// The mesh of a part that is made by a script.
pub fn mesh(code: &str, params: &Value) -> Result<Mesh, String> {
    let mut output = run_script(code, params)?;
    let count = output.parts.len() + usize::from(output.returned.is_some());
    match (output.returned, output.parts.pop()) {
        (Some(mesh), None) => Ok(mesh),
        (None, Some(part)) if count == 1 => Ok(baked(part.mesh, &part.transform)),
        _ => Err(match count {
            0 => NOTHING.into(),
            _ => format!("The script of one part has to make one mesh, and this makes {count}. Use run_geometry_script with a group"),
        }),
    }
}

const NOTHING: &str = "The script made nothing. Return a mesh, or emit(name, mesh) for every part";

/// The mesh of an emitted part where the script puts it, so that it stays right when its place
/// depends on the parameters.
fn baked(mesh: Mesh, transform: &Transform) -> Mesh {
    let place = transform.matrix();
    if place == glam::Mat4::IDENTITY { mesh } else { modeling::transformed(&mesh, place) }
}

/// What scripts can call, for the tool list.
pub fn reference() -> String {
    functions::reference()
}

/// The tool `run_geometry_script`.
pub fn run(scene: &mut Scene, history: &mut UndoHistory, args: &Value) -> Result<IpcResponse, String> {
    let code = args["code"].as_str().ok_or("run_geometry_script needs `code`")?;
    let params = if args["params"].is_null() { json!({}) } else { args["params"].clone() };
    let Output { mut parts, returned, log } = run_script(code, &params)?;
    match returned {
        Some(mesh) => parts.push(Part {
            name: args["name"].as_str().unwrap_or("Script Part").trim().into(),
            mesh,
            transform: Transform::default(),
            look: if args["color"].is_null() { json!({}) } else { json!({ "color": args["color"] }) },
        }),
        None => {
            if let Some(key) = ["name", "color"].into_iter().find(|key| !args[*key].is_null()) {
                return Err(format!("`{key}` is for the mesh that a script returns, and this one emits its parts. Pass it to emit"));
            }
        }
    }
    let single = parts.len() == 1;
    let parametric = args["parametric"].as_bool().unwrap_or(single);
    match parts.len() {
        0 => return Err(NOTHING.into()),
        1 => {}
        count if parametric => {
            return Err(format!("Only one part can keep its script, and this makes {count}. Run it again with group and clear_group to change them"));
        }
        _ => {}
    }

    // Everything the script made is put in its place as a whole.
    let (turn, size) = (parse_vec3(&args["rotation_deg"], glam::Vec3::ZERO), parse_vec3(&args["scale"], glam::Vec3::ONE));
    let moved = parse_vec3(&args["position"], glam::Vec3::ZERO);
    for part in &mut parts {
        if parametric {
            part.mesh = baked(std::mem::take(&mut part.mesh), &part.transform);
            part.transform = Transform::default();
        }
        let placed = groups::turned(&part.transform, turn, size);
        part.transform = placed.ok_or_else(|| format!("This `scale` would skew '{}', which is turned. Use the same scale for X, Y and Z", part.name))?;
        part.transform.translation += moved;
    }

    // Names within the group, each once.
    let group = args["group"].as_str().map(|group| group.trim().trim_matches('/').trim()).filter(|group| !group.is_empty());
    let mut used = HashSet::new();
    for part in &mut parts {
        let inside = |group: &str| part.name.to_lowercase().starts_with(&format!("{}/", group.to_lowercase()));
        if let Some(group) = group.filter(|group| !inside(group)) {
            part.name = format!("{group}/{}", part.name);
        }
        let name = part.name.clone();
        let mut n = 2;
        while !used.insert(part.name.to_lowercase()) {
            part.name = format!("{name} {n}");
            n += 1;
        }
    }

    history.record("MCP: run_geometry_script", scene);
    // Parts that are made again stay the same parts, with their comments and materials.
    let mut old: HashMap<String, u64> = HashMap::new();
    if let Some(group) = group.filter(|_| args["clear_group"] == true) {
        let (whole, prefix) = (group.to_lowercase(), format!("{}/", group.to_lowercase()));
        let inside = |name: &str| name == whole || name.starts_with(&prefix);
        let names = scene.objects.iter().map(|o| (o.name.to_lowercase(), o.id)).filter(|(name, _)| inside(name));
        old = names.filter(|(name, _)| used.contains(name)).collect();
        let kept: HashSet<u64> = old.values().copied().collect();
        let gone = |o: &crate::scene::SceneObject| !kept.contains(&o.id) && inside(&o.name.to_lowercase());
        let removed = scene.objects.iter().filter(|o| gone(o)).map(|o| o.id).collect();
        crate::links::before_removal(scene, &removed);
        scene.objects.retain(|o| !gone(o));
    }
    let before = scene.objects.len();
    let (mut made, mut triangles) = (Vec::new(), 0);
    for part in parts {
        triangles += crate::agent_tools::triangle_count(&part.mesh);
        let again = old.get(&part.name.to_lowercase()).and_then(|id| scene.objects.iter().position(|o| o.id == *id));
        let painted = part.mesh.colors.iter().any(|c| *c != [1.0; 3]);
        let idx = match again {
            Some(idx) => {
                let object = &mut scene.objects[idx];
                object.mesh = part.mesh;
                object.voxel_grid = None;
                object.recipe = None;
                object.modifiers.clear();
                idx
            }
            // Paint multiplies the colour of the part, so it shows as it is on a white one.
            None => {
                let idx = scene.add_mesh_object(part.name, part.mesh, if painted { [1.0; 3] } else { [0.78, 0.80, 0.85] });
                scene.make_name_free(idx);
                idx
            }
        };
        let object = &mut scene.objects[idx];
        object.transform = part.transform;
        // The script says where it goes, also when it moves with another part.
        object.seen = Default::default();
        change_look(object, &part.look)?;
        if parametric {
            parametric::remember_script(scene, idx, code, &params);
        }
        made.push(idx);
    }
    scene.selected_object = made.first().copied();
    let kept = made.iter().filter(|&&idx| idx < before).count();
    let first = &scene.objects[made[0]];
    let mut data = json!({
        "parts": made.iter().take(100).map(|&i| json!({"object_id": scene.objects[i].id, "name": scene.objects[i].name})).collect::<Vec<_>>(),
        "triangles": triangles,
    });
    if single {
        data["object_id"] = json!(first.id);
    }
    if parametric {
        data["recipe"] = json!("update_part_recipe changes its params or code");
    }
    if kept > 0 {
        data["made_again"] = json!(kept);
    }
    if let Some((low, high)) = crate::agent_tools::parts_bounds(scene, &made) {
        data["world_bounds_min"] = json!(crate::agent_tools::round3(low));
        data["world_bounds_max"] = json!(crate::agent_tools::round3(high));
    }
    if !log.is_empty() {
        data["log"] = json!(log);
    }
    let what = match (single, group) {
        (true, _) => format!("'{}'", first.name),
        (false, Some(group)) => format!("'{group}' ({} parts)", made.len()),
        (false, None) => format!("{} parts", made.len()),
    };
    Ok(IpcResponse::success(format!("The script made {what}"), data))
}
