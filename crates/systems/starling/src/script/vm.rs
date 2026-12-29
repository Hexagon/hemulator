//! Runs a parsed program.

use super::ast::{BinOp, Block, Expr, FuncProto, StmtKind, UpSource};
use super::value::{Cell, Closure, Key, Native, NativeFn, Shared, Table, Value, MAX_TEXT};
use super::ScriptError;
use crate::machine::Machine;
use std::collections::HashMap;
use std::sync::Arc;

/// How deep functions may call each other
const MAX_DEPTH: usize = 200;
/// Expressions and blocks within each other, over all calls. The stack of the
/// machine has room for many more.
const MAX_NESTING: usize = 2000;
/// What a call of a built-in function counts, in statements
const BUILT_IN: u64 = 20;

enum Flow {
    Normal,
    Break,
    Return(Value),
}

struct Frame {
    slots: Vec<Cell>,
    closure: Arc<Closure>,
}

pub struct Vm {
    pub globals: HashMap<Arc<str>, Value>,
    pub machine: Machine,
    /// Statements run since the host last reset it, and how many it allows
    pub steps: u64,
    pub step_limit: u64,
    depth: usize,
    nesting: usize,
    line: u32,
}

fn new_cell(v: Value) -> Cell {
    Arc::new(Shared::new(v))
}

impl Vm {
    pub fn new(machine: Machine) -> Self {
        Self {
            globals: HashMap::new(),
            machine,
            steps: 0,
            step_limit: u64::MAX,
            depth: 0,
            nesting: 0,
            line: 0,
        }
    }

    pub fn define(&mut self, name: &'static str, f: NativeFn) {
        self.globals
            .insert(name.into(), Value::Native(Arc::new(Native { name, f })));
    }

    pub fn global(&self, name: &str) -> Value {
        self.globals.get(name).cloned().unwrap_or_default()
    }

    fn err(&self, message: impl Into<String>) -> ScriptError {
        ScriptError {
            line: self.line,
            message: message.into(),
        }
    }

    /// Run the program's main code
    pub fn run_main(&mut self, proto: Arc<FuncProto>) -> Result<(), ScriptError> {
        let closure = Arc::new(Closure {
            proto,
            upvals: Vec::new(),
        });
        self.call(&Value::Func(closure), Vec::new())?;
        Ok(())
    }

    /// Call a global function if the program has one
    pub fn call_global(
        &mut self,
        name: &str,
        args: Vec<Value>,
    ) -> Result<Option<Value>, ScriptError> {
        let f = self.global(name);
        if matches!(f, Value::Nil) {
            return Ok(None);
        }
        self.call(&f, args).map(Some)
    }

    pub fn call(&mut self, f: &Value, args: Vec<Value>) -> Result<Value, ScriptError> {
        match f {
            Value::Func(c) => {
                if self.depth >= MAX_DEPTH {
                    return Err(self.err(
                        "functions called each other too deeply (a function that never stops calling itself?)",
                    ));
                }
                let mut frame = Frame {
                    slots: (0..c.proto.slots).map(|_| new_cell(Value::Nil)).collect(),
                    closure: c.clone(),
                };
                for (i, arg) in args.into_iter().take(c.proto.params).enumerate() {
                    *frame.slots[i].borrow_mut() = arg;
                }
                let line = self.line;
                self.depth += 1;
                let flow = self.exec_block(&c.proto.body, &mut frame);
                self.depth -= 1;
                let result = match flow? {
                    Flow::Return(v) => v,
                    _ => Value::Nil,
                };
                self.line = line;
                Ok(result)
            }
            Value::Native(n) => {
                self.work(BUILT_IN)?;
                (n.f)(self, &args).map_err(|m| self.err(m))
            }
            other => Err(self.err(format!(
                "tried to call {}, not a function",
                other.type_name()
            ))),
        }
    }

    fn tick(&mut self) -> Result<(), ScriptError> {
        self.work(1)
    }

    /// Count work that takes about as long as so many statements
    pub fn work(&mut self, statements: u64) -> Result<(), ScriptError> {
        self.steps += statements;
        if self.steps > self.step_limit {
            return Err(self
                .err("the game ran too long without finishing a frame (a loop that never ends?)"));
        }
        Ok(())
    }

    /// Go one level into the program; the caller goes back out by itself
    fn enter(&mut self) -> Result<(), ScriptError> {
        if self.nesting >= MAX_NESTING {
            return Err(self.err("functions and calculations are too deep in each other"));
        }
        self.nesting += 1;
        Ok(())
    }

    fn exec_block(&mut self, block: &Block, frame: &mut Frame) -> Result<Flow, ScriptError> {
        self.enter()?;
        let flow = self.exec_statements(block, frame);
        self.nesting -= 1;
        flow
    }

    fn exec_statements(&mut self, block: &Block, frame: &mut Frame) -> Result<Flow, ScriptError> {
        for stmt in block {
            self.line = stmt.line;
            self.tick()?;
            match self.exec(&stmt.kind, frame)? {
                Flow::Normal => {}
                flow => return Ok(flow),
            }
        }
        Ok(Flow::Normal)
    }

    fn exec(&mut self, kind: &StmtKind, frame: &mut Frame) -> Result<Flow, ScriptError> {
        match kind {
            StmtKind::Local(slots, exprs) => {
                let values = self.eval_list(exprs, slots.len(), frame)?;
                for (&slot, v) in slots.iter().zip(values) {
                    frame.slots[slot] = new_cell(v);
                }
            }
            StmtKind::Assign(targets, exprs) => {
                // Single assignment is the common case
                if let ([target], [expr]) = (targets.as_slice(), exprs.as_slice()) {
                    let v = self.eval(expr, frame)?;
                    self.assign(target, v, frame)?;
                } else {
                    let values = self.eval_list(exprs, targets.len(), frame)?;
                    for (target, v) in targets.iter().zip(values) {
                        self.assign(target, v, frame)?;
                    }
                }
            }
            StmtKind::OpAssign(target, op, expr) => {
                let old = self.eval(target, frame)?;
                let rhs = self.eval(expr, frame)?;
                let v = self.binary(*op, old, rhs)?;
                self.assign(target, v, frame)?;
            }
            StmtKind::Expr(e) => {
                self.eval(e, frame)?;
            }
            StmtKind::If(arms, other) => {
                for (cond, body) in arms {
                    if self.eval(cond, frame)?.truthy() {
                        return self.exec_block(body, frame);
                    }
                }
                if let Some(body) = other {
                    return self.exec_block(body, frame);
                }
            }
            StmtKind::While(cond, body) => {
                while self.eval(cond, frame)?.truthy() {
                    self.tick()?;
                    match self.exec_block(body, frame)? {
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        Flow::Normal => {}
                    }
                }
            }
            StmtKind::Repeat(body, cond) => loop {
                self.tick()?;
                match self.exec_block(body, frame)? {
                    Flow::Break => break,
                    Flow::Return(v) => return Ok(Flow::Return(v)),
                    Flow::Normal => {}
                }
                if self.eval(cond, frame)?.truthy() {
                    break;
                }
            },
            StmtKind::NumFor {
                slot,
                start,
                end,
                step,
                body,
            } => {
                let v = self.eval(start, frame)?;
                let start = self.number(v, "the start of `for`")?;
                let v = self.eval(end, frame)?;
                let end = self.number(v, "the end of `for`")?;
                let step = match step {
                    Some(e) => {
                        let v = self.eval(e, frame)?;
                        self.number(v, "the step of `for`")?
                    }
                    None => 1.0,
                };
                if step == 0.0 {
                    return Err(self.err("the step of `for` cannot be 0"));
                }
                let mut i = start;
                while (step > 0.0 && i <= end) || (step < 0.0 && i >= end) {
                    self.tick()?;
                    frame.slots[*slot] = new_cell(Value::Num(i));
                    match self.exec_block(body, frame)? {
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        Flow::Normal => {}
                    }
                    i += step;
                }
            }
            StmtKind::Pairs {
                key,
                value,
                table,
                ordered,
                body,
            } => {
                let t = match self.eval(table, frame)? {
                    Value::Table(t) => t,
                    other => {
                        return Err(self.err(format!(
                            "{} needs a table, not {}",
                            if *ordered { "ipairs" } else { "pairs" },
                            other.type_name()
                        )))
                    }
                };
                let mut run =
                    |vm: &mut Self, k: Value, v: Value| -> Result<Option<Flow>, ScriptError> {
                        vm.tick()?;
                        frame.slots[*key] = new_cell(k);
                        if let Some(slot) = value {
                            frame.slots[*slot] = new_cell(v);
                        }
                        Ok(match vm.exec_block(body, frame)? {
                            Flow::Break => Some(Flow::Normal),
                            Flow::Return(v) => Some(Flow::Return(v)),
                            Flow::Normal => None,
                        })
                    };
                if *ordered {
                    let mut i = 1;
                    loop {
                        let v = t.borrow().get_key(&Key::Int(i));
                        if matches!(v, Value::Nil) {
                            break;
                        }
                        if let Some(flow) = run(self, Value::Num(i as f64), v)? {
                            return Ok(flow);
                        }
                        i += 1;
                    }
                } else {
                    let entries = t.borrow().entries();
                    for (k, v) in entries {
                        if let Some(flow) = run(self, k, v)? {
                            return Ok(flow);
                        }
                    }
                }
            }
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(e, frame)?,
                    None => Value::Nil,
                };
                return Ok(Flow::Return(v));
            }
            StmtKind::Break => return Ok(Flow::Break),
            StmtKind::Do(body) => return self.exec_block(body, frame),
        }
        Ok(Flow::Normal)
    }

    fn eval_list(
        &mut self,
        exprs: &[Expr],
        n: usize,
        frame: &mut Frame,
    ) -> Result<Vec<Value>, ScriptError> {
        let mut values = Vec::with_capacity(n.max(exprs.len()));
        for e in exprs {
            values.push(self.eval(e, frame)?);
        }
        values.resize(n.max(values.len()), Value::Nil);
        Ok(values)
    }

    fn assign(&mut self, target: &Expr, v: Value, frame: &mut Frame) -> Result<(), ScriptError> {
        match target {
            Expr::Local(slot) => *frame.slots[*slot].borrow_mut() = v,
            Expr::Upval(i) => *frame.closure.upvals[*i].borrow_mut() = v,
            Expr::Global(name) => {
                self.globals.insert(name.clone(), v);
            }
            Expr::Index(obj, key) => {
                let o = self.eval(obj, frame)?;
                let k = self.eval(key, frame)?;
                match o {
                    Value::Table(t) => t.borrow_mut().set(k, v).map_err(|m| self.err(m))?,
                    other => {
                        return Err(self.err(format!(
                            "tried to set {} in {}{}, not a table",
                            describe_key(&k),
                            other.type_name(),
                            name_of(obj)
                        )))
                    }
                }
            }
            _ => return Err(self.err("cannot set this")),
        }
        Ok(())
    }

    fn number(&self, v: Value, what: &str) -> Result<f64, ScriptError> {
        match v {
            Value::Num(n) => Ok(n),
            other => Err(self.err(format!(
                "{what} must be a number, not {}",
                other.type_name()
            ))),
        }
    }

    fn eval(&mut self, e: &Expr, frame: &mut Frame) -> Result<Value, ScriptError> {
        // Most expressions are only a value
        match e {
            Expr::Num(n) => return Ok(Value::Num(*n)),
            Expr::Local(slot) => return Ok(frame.slots[*slot].borrow().clone()),
            _ => {}
        }
        self.enter()?;
        let value = self.eval_nested(e, frame);
        self.nesting -= 1;
        value
    }

    fn eval_nested(&mut self, e: &Expr, frame: &mut Frame) -> Result<Value, ScriptError> {
        Ok(match e {
            Expr::Nil => Value::Nil,
            Expr::Bool(b) => Value::Bool(*b),
            Expr::Num(n) => Value::Num(*n),
            Expr::Str(s) => Value::Str(s.clone()),
            Expr::Local(slot) => frame.slots[*slot].borrow().clone(),
            Expr::Upval(i) => frame.closure.upvals[*i].borrow().clone(),
            Expr::Global(name) => self.globals.get(name).cloned().unwrap_or_default(),
            Expr::Index(obj, key) => {
                let o = self.eval(obj, frame)?;
                let k = self.eval(key, frame)?;
                self.index(&o, &k, obj)?
            }
            Expr::Call(f, args) => {
                let fv = self.eval(f, frame)?;
                if !matches!(fv, Value::Func(_) | Value::Native(_)) {
                    return Err(self.err(format!(
                        "tried to call {}{}, not a function",
                        fv.type_name(),
                        name_of(f)
                    )));
                }
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, frame)?);
                }
                self.call(&fv, values)?
            }
            Expr::Method(obj, name, args) => {
                let o = self.eval(obj, frame)?;
                let fv = self.index(&o, &Value::Str(name.clone()), obj)?;
                if !matches!(fv, Value::Func(_) | Value::Native(_)) {
                    return Err(self.err(format!("`{name}` is {}, not a function", fv.type_name())));
                }
                let mut values = Vec::with_capacity(args.len() + 1);
                values.push(o);
                for a in args {
                    values.push(self.eval(a, frame)?);
                }
                self.call(&fv, values)?
            }
            Expr::Func(proto) => {
                let upvals = proto
                    .upvals
                    .iter()
                    .map(|s| match *s {
                        UpSource::Local(slot) => frame.slots[slot].clone(),
                        UpSource::Upval(i) => frame.closure.upvals[i].clone(),
                    })
                    .collect();
                Value::Func(Arc::new(Closure {
                    proto: proto.clone(),
                    upvals,
                }))
            }
            Expr::Table(fields) => {
                let mut t = Table::default();
                let mut n = 1.0;
                for (key, value) in fields {
                    let v = self.eval(value, frame)?;
                    let k = match key {
                        Some(k) => self.eval(k, frame)?,
                        None => {
                            let k = Value::Num(n);
                            n += 1.0;
                            k
                        }
                    };
                    t.set(k, v).map_err(|m| self.err(m))?;
                }
                Value::new_table(t)
            }
            Expr::Bin(op, l, r) => {
                let a = self.eval(l, frame)?;
                let b = self.eval(r, frame)?;
                self.binary(*op, a, b)?
            }
            Expr::And(l, r) => {
                let a = self.eval(l, frame)?;
                if a.truthy() {
                    self.eval(r, frame)?
                } else {
                    a
                }
            }
            Expr::Or(l, r) => {
                let a = self.eval(l, frame)?;
                if a.truthy() {
                    a
                } else {
                    self.eval(r, frame)?
                }
            }
            Expr::Not(x) => Value::Bool(!self.eval(x, frame)?.truthy()),
            Expr::Neg(x) => match self.eval(x, frame)? {
                Value::Num(n) => Value::Num(-n),
                other => {
                    return Err(self.err(format!("cannot make {} negative", other.type_name())))
                }
            },
            Expr::Len(x) => match self.eval(x, frame)? {
                Value::Str(s) => Value::Num(s.chars().count() as f64),
                Value::Table(t) => Value::Num(t.borrow().len() as f64),
                other => {
                    return Err(self.err(format!(
                        "cannot count {}{}",
                        other.type_name(),
                        name_of(x)
                    )))
                }
            },
        })
    }

    fn index(&self, o: &Value, k: &Value, obj: &Expr) -> Result<Value, ScriptError> {
        match o {
            Value::Table(t) => Ok(t.borrow().get(k)),
            other => Err(self.err(format!(
                "tried to get {} from {}{}",
                describe_key(k),
                other.type_name(),
                name_of(obj)
            ))),
        }
    }

    fn join(&self, a: &Value, b: &Value) -> Result<Value, ScriptError> {
        let text = a.to_text() + &b.to_text();
        if text.len() > MAX_TEXT {
            return Err(self.err(format!("a text cannot be longer than {MAX_TEXT} letters")));
        }
        Ok(Value::Str(text.into()))
    }

    fn binary(&self, op: BinOp, a: Value, b: Value) -> Result<Value, ScriptError> {
        use BinOp::*;
        if let (Value::Num(x), Value::Num(y)) = (&a, &b) {
            let (x, y) = (*x, *y);
            return Ok(match op {
                Add => Value::Num(x + y),
                Sub => Value::Num(x - y),
                Mul => Value::Num(x * y),
                Div => Value::Num(x / y),
                IntDiv => Value::Num((x / y).floor()),
                Mod => Value::Num(x - (x / y).floor() * y),
                Pow => Value::Num(x.powf(y)),
                Concat => self.join(&a, &b)?,
                Eq => Value::Bool(x == y),
                Ne => Value::Bool(x != y),
                Lt => Value::Bool(x < y),
                Le => Value::Bool(x <= y),
                Gt => Value::Bool(x > y),
                Ge => Value::Bool(x >= y),
            });
        }
        Ok(match op {
            Eq => Value::Bool(a.equals(&b)),
            Ne => Value::Bool(!a.equals(&b)),
            Concat => self.join(&a, &b)?,
            // + joins texts too, as many first-time programmers expect
            Add if matches!(a, Value::Str(_)) || matches!(b, Value::Str(_)) => self.join(&a, &b)?,
            Lt | Le | Gt | Ge => {
                let ord = match (&a, &b) {
                    (Value::Str(x), Value::Str(y)) => x.cmp(y),
                    _ => {
                        return Err(self.err(format!(
                            "cannot compare {} with {}",
                            a.type_name(),
                            b.type_name()
                        )))
                    }
                };
                Value::Bool(match op {
                    Lt => ord.is_lt(),
                    Le => ord.is_le(),
                    Gt => ord.is_gt(),
                    _ => ord.is_ge(),
                })
            }
            _ => {
                let bad = if matches!(a, Value::Num(_)) { &b } else { &a };
                return Err(self.err(format!("cannot do math with {}", bad.type_name())));
            }
        })
    }
}

fn describe_key(k: &Value) -> String {
    match k {
        Value::Str(s) => format!("`{s}`"),
        other => format!("[{}]", other.to_text()),
    }
}

/// " (`name`)" for an expression that is a plain name or field
fn name_of(e: &Expr) -> String {
    match e {
        Expr::Global(n) => format!(" (`{n}`)"),
        Expr::Index(_, k) => match &**k {
            Expr::Str(s) => format!(" (`{s}`)"),
            _ => String::new(),
        },
        _ => String::new(),
    }
}
