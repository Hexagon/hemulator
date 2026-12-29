//! Values of the script language.

use super::ast::FuncProto;
use super::vm::Vm;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Most bytes of a text, and most entries of a table. More is a mistake in the
/// game, and must not use up the memory.
pub const MAX_TEXT: usize = 100_000;
pub const MAX_ENTRIES: usize = 200_000;

/// A value with several owners, as `RefCell`. A machine can move to another thread,
/// so it has a lock, which nobody waits for: one thread at a time runs a game.
#[derive(Default)]
pub struct Shared<T>(RwLock<T>);

impl<T> Shared<T> {
    pub fn new(value: T) -> Self {
        Self(RwLock::new(value))
    }

    pub fn borrow(&self) -> RwLockReadGuard<'_, T> {
        self.0.try_read().expect("changed at the same time")
    }

    pub fn borrow_mut(&self) -> RwLockWriteGuard<'_, T> {
        self.0.try_write().expect("in use")
    }

    fn into_inner(self) -> T {
        self.0.into_inner().unwrap_or_else(|e| e.into_inner())
    }
}

/// Drop values and all that only they own, in a loop: a list of tables in tables
/// can be too deep for the stack.
fn drop_all(mut values: Vec<Value>) {
    while let Some(value) = values.pop() {
        match value {
            Value::Table(table) => {
                if let Some(table) = Arc::into_inner(table) {
                    values.append(&mut table.into_inner().take_values());
                }
            }
            Value::Func(closure) => {
                if let Some(mut closure) = Arc::into_inner(closure) {
                    values.append(&mut closure.take_values());
                }
            }
            _ => {}
        }
    }
}

pub type Cell = Arc<Shared<Value>>;

/// A built-in function: it gets the machine and the arguments
pub type NativeFn = fn(&mut Vm, &[Value]) -> Result<Value, String>;

#[derive(Clone)]
pub struct Native {
    pub name: &'static str,
    pub f: NativeFn,
}

pub struct Closure {
    pub proto: Arc<FuncProto>,
    pub upvals: Vec<Cell>,
}

impl Closure {
    fn take_values(&mut self) -> Vec<Value> {
        let cells = std::mem::take(&mut self.upvals).into_iter();
        cells
            .filter_map(Arc::into_inner)
            .map(Shared::into_inner)
            .collect()
    }
}

impl Drop for Closure {
    fn drop(&mut self) {
        drop_all(self.take_values());
    }
}

#[derive(Clone, Default)]
pub enum Value {
    #[default]
    Nil,
    Bool(bool),
    Num(f64),
    Str(Arc<str>),
    Table(Arc<Shared<Table>>),
    Func(Arc<Closure>),
    Native(Arc<Native>),
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_text())
    }
}

/// A number as the scripts show it: whole numbers without a point, others
/// with at most four decimals
pub fn format_number(n: f64) -> String {
    if n.is_nan() {
        return "nan".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "inf" } else { "-inf" }.into();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let s = format!("{n:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

impl Value {
    pub fn truthy(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "a true/false value",
            Value::Num(_) => "a number",
            Value::Str(_) => "a text",
            Value::Table(_) => "a table",
            Value::Func(_) | Value::Native(_) => "a function",
        }
    }

    pub fn to_text(&self) -> String {
        match self {
            Value::Nil => "nil".into(),
            Value::Bool(b) => b.to_string(),
            Value::Num(n) => format_number(*n),
            Value::Str(s) => s.to_string(),
            Value::Table(_) => "table".into(),
            Value::Func(c) => format!("function {}", c.proto.name),
            Value::Native(n) => format!("function {}", n.name),
        }
    }

    pub fn equals(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Nil, Value::Nil) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Num(a), Value::Num(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Table(a), Value::Table(b)) => Arc::ptr_eq(a, b),
            (Value::Func(a), Value::Func(b)) => Arc::ptr_eq(a, b),
            (Value::Native(a), Value::Native(b)) => a.name == b.name,
            _ => false,
        }
    }

    pub fn new_table(table: Table) -> Value {
        Value::Table(Arc::new(Shared::new(table)))
    }
}

/// A table key: numbers that are whole are keys of the list part
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Int(i64),
    Float(u64),
    Str(Arc<str>),
    Bool(bool),
    /// Tables and functions by identity
    Ptr(usize),
}

impl Key {
    pub fn from_value(v: &Value) -> Result<Key, String> {
        Ok(match v {
            Value::Nil => return Err("a table key cannot be nil".into()),
            Value::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 9e15 {
                    Key::Int(*n as i64)
                } else if n.is_nan() {
                    return Err("a table key cannot be nan".into());
                } else {
                    Key::Float(n.to_bits())
                }
            }
            Value::Str(s) => Key::Str(s.clone()),
            Value::Bool(b) => Key::Bool(*b),
            Value::Table(t) => Key::Ptr(Arc::as_ptr(t) as *const () as usize),
            Value::Func(f) => Key::Ptr(Arc::as_ptr(f) as *const () as usize),
            Value::Native(f) => Key::Ptr(Arc::as_ptr(f) as *const () as usize),
        })
    }

    pub fn to_value(&self, keep: &HashMap<Key, (Value, Value)>) -> Value {
        match self {
            Key::Int(i) => Value::Num(*i as f64),
            Key::Float(bits) => Value::Num(f64::from_bits(*bits)),
            Key::Str(s) => Value::Str(s.clone()),
            Key::Bool(b) => Value::Bool(*b),
            Key::Ptr(_) => keep.get(self).map(|(k, _)| k.clone()).unwrap_or_default(),
        }
    }
}

/// A table: a list (keys 1, 2, 3 ...) and other keys. Each entry of the map
/// keeps its key's value too, so tables used as keys come back out.
#[derive(Default)]
pub struct Table {
    pub list: Vec<Value>,
    pub map: HashMap<Key, (Value, Value)>,
}

impl Drop for Table {
    fn drop(&mut self) {
        if !self.is_empty() {
            drop_all(self.take_values());
        }
    }
}

impl Table {
    fn take_values(&mut self) -> Vec<Value> {
        let mut values = std::mem::take(&mut self.list);
        let rest = std::mem::take(&mut self.map).into_values();
        values.extend(rest.flat_map(|(key, value)| [key, value]));
        values
    }

    /// Whether another entry fits
    pub fn check_room(&self) -> Result<(), String> {
        if self.list.len() + self.map.len() >= MAX_ENTRIES {
            return Err(format!(
                "a table cannot have more than {MAX_ENTRIES} entries"
            ));
        }
        Ok(())
    }

    pub fn get(&self, key: &Value) -> Value {
        let Ok(k) = Key::from_value(key) else {
            return Value::Nil;
        };
        self.get_key(&k)
    }

    pub fn get_key(&self, k: &Key) -> Value {
        if let Key::Int(i) = k {
            if *i >= 1 && (*i as usize) <= self.list.len() {
                return self.list[*i as usize - 1].clone();
            }
        }
        self.map.get(k).map(|(_, v)| v.clone()).unwrap_or_default()
    }

    pub fn get_str(&self, key: &str) -> Value {
        self.get_key(&Key::Str(key.into()))
    }

    pub fn set(&mut self, key: Value, value: Value) -> Result<(), String> {
        let k = Key::from_value(&key)?;
        if let Key::Int(i) = k {
            let len = self.list.len() as i64;
            if i >= 1 && i <= len {
                self.list[i as usize - 1] = value;
                // Nil at the end makes the list shorter
                while matches!(self.list.last(), Some(Value::Nil)) {
                    self.list.pop();
                }
                return Ok(());
            }
            if i == len + 1 {
                if matches!(value, Value::Nil) {
                    self.map.remove(&k);
                    return Ok(());
                }
                self.check_room()?;
                self.list.push(value);
                // Keys after it that were in the map join the list
                loop {
                    let next = Key::Int(self.list.len() as i64 + 1);
                    match self.map.remove(&next) {
                        Some((_, v)) => self.list.push(v),
                        None => break,
                    }
                }
                return Ok(());
            }
        }
        if matches!(value, Value::Nil) {
            self.map.remove(&k);
        } else {
            self.check_room()?;
            self.map.insert(k, (key, value));
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty() && self.map.is_empty()
    }

    /// All keys and values: the list in order, then the rest sorted, so a
    /// game runs the same way every time
    pub fn entries(&self) -> Vec<(Value, Value)> {
        let mut out: Vec<(Value, Value)> = self
            .list
            .iter()
            .enumerate()
            .map(|(i, v)| (Value::Num(i as f64 + 1.0), v.clone()))
            .collect();
        let mut rest: Vec<(&Key, &(Value, Value))> = self.map.iter().collect();
        rest.sort_by(|a, b| key_order(a.0, b.0));
        out.extend(rest.into_iter().map(|(_, (k, v))| (k.clone(), v.clone())));
        out
    }
}

fn key_order(a: &Key, b: &Key) -> std::cmp::Ordering {
    let rank = |k: &Key| match k {
        Key::Int(_) | Key::Float(_) => 0,
        Key::Str(_) => 1,
        Key::Bool(_) => 2,
        Key::Ptr(_) => 3,
    };
    let num = |k: &Key| match k {
        Key::Int(i) => *i as f64,
        Key::Float(b) => f64::from_bits(*b),
        _ => 0.0,
    };
    rank(a).cmp(&rank(b)).then_with(|| match (a, b) {
        (Key::Str(x), Key::Str(y)) => x.cmp(y),
        (Key::Bool(x), Key::Bool(y)) => x.cmp(y),
        (Key::Ptr(x), Key::Ptr(y)) => x.cmp(y),
        _ => num(a).total_cmp(&num(b)),
    })
}
