//! Works out the type of everything in a program, so that nobody has to write it down.
//!
//! The functions that can be reached are looked at again and again until nothing new comes
//! out. A number is whole until a fraction gets into it. Tables are records, with names,
//! or lists, with numbers; which one it is shows in how the program uses it.

use super::ast::*;
use super::builtins::{self, Gives, Kind, SPECIAL};
use super::{CompileError, Names};
use std::rc::Rc;

/// A type, or a place for one that is not known yet
pub type Node = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Info {
    /// The same as another
    Link(Node),
    Unknown,
    Number {
        is_fixed: bool,
    },
    Bool,
    Str,
    /// A record or a list
    Table,
    List(Node),
    Record(usize),
}

/// What is known in the end
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Int,
    Fixed,
    Bool,
    Str,
    List(Node),
    Record(usize),
}

impl Type {
    /// It is an address.
    pub fn is_pointer(self) -> bool {
        matches!(self, Self::Str | Self::List(_) | Self::Record(_))
    }

    /// The number that stands for `nil`. An odd address stops the processor when it is
    /// used.
    pub fn nil(self) -> i32 {
        match self {
            Self::Int | Self::Fixed => builtins::NONE,
            Self::Bool => 0,
            _ => 1,
        }
    }
}

#[derive(Debug)]
pub struct Field {
    pub name: Rc<str>,
    pub node: Node,
    is_set: bool,
    /// Where it is read first
    line: u32,
}

struct Signature {
    locals: Vec<Node>,
    result: Node,
    has_result: bool,
    is_used: bool,
}

pub struct Types<'a> {
    program: &'a Program,
    names: &'a Names,
    /// The library may use what games may not, and is compiled as a whole.
    is_library: bool,
    nodes: Vec<Info>,
    exprs: Vec<Node>,
    globals: Vec<Node>,
    is_set: Vec<bool>,
    functions: Vec<Signature>,
    records: Vec<Vec<Field>>,
    /// Types without anything inside, for results
    int: Node,
    fixed: Node,
    boolean: Node,
    string: Node,
    current: usize,
    has_changed: bool,
}

/// Functions of the library that only it can use, and how many numbers they take
pub const SYSTEM: [(&str, usize); 13] = [
    ("peek8", 1),
    ("peek16", 1),
    ("peek32", 1),
    ("poke8", 2),
    ("poke16", 2),
    ("poke32", 2),
    ("shl", 2),
    ("shr", 2),
    ("band", 2),
    ("bor", 2),
    ("bxor", 2),
    ("mul16", 2),
    ("call", 1),
];

type Checked<T> = Result<T, CompileError>;

fn error<T>(line: u32, message: impl Into<String>) -> Checked<T> {
    Err(CompileError {
        line,
        message: message.into(),
    })
}

impl<'a> Types<'a> {
    pub fn check(program: &'a Program, names: &'a Names, is_library: bool) -> Checked<Self> {
        let mut types = Self {
            program,
            names,
            is_library,
            nodes: Vec::new(),
            exprs: Vec::new(),
            globals: Vec::new(),
            is_set: vec![false; program.globals.len()],
            functions: Vec::new(),
            records: Vec::new(),
            int: 0,
            fixed: 0,
            boolean: 0,
            string: 0,
            current: 0,
            has_changed: true,
        };
        types.int = types.node(Info::Number { is_fixed: false });
        types.fixed = types.node(Info::Number { is_fixed: true });
        types.boolean = types.node(Info::Bool);
        types.string = types.node(Info::Str);
        types.exprs = types.unknown(program.exprs);
        types.globals = types.unknown(program.globals.len());
        for (n, function) in program.functions.iter().enumerate() {
            let is_start = ["init", "update", "draw", "irq2", "irq3"].contains(&&*function.name);
            if is_start && function.params > 0 {
                let message = format!("`{}` takes nothing between its brackets", function.name);
                return error(function.line, message);
            }
            let signature = Signature {
                locals: types.unknown(function.locals.len()),
                result: types.unknown(1)[0],
                has_result: false,
                is_used: n == 0 || is_start || is_library,
            };
            types.functions.push(signature);
        }
        while types.has_changed {
            types.has_changed = false;
            for n in 0..program.functions.len() {
                if types.functions[n].is_used {
                    types.current = n;
                    types.block(&program.functions[n].body)?;
                }
            }
        }
        types.finish()?;
        Ok(types)
    }

    /// Look for what never got a value.
    fn finish(&mut self) -> Checked<()> {
        for field in self.records.iter().flatten() {
            if !field.is_set {
                let message = format!("nothing ever sets `.{}`", field.name);
                return error(field.line, message);
            }
        }
        if let Some(record) = self.records.iter().find(|record| record.len() > 32) {
            let line = record[32].line;
            return error(line, "a table can have at most 32 names");
        }
        Ok(())
    }

    // --- Results ---

    fn type_of(&self, node: Node) -> Type {
        match self.nodes[self.find(node)] {
            Info::Link(_) | Info::Unknown | Info::Number { is_fixed: false } => Type::Int,
            Info::Number { is_fixed: true } => Type::Fixed,
            Info::Bool => Type::Bool,
            Info::Str => Type::Str,
            Info::Table => Type::List(self.int),
            Info::List(element) => Type::List(element),
            Info::Record(n) => Type::Record(n),
        }
    }

    pub fn expr(&self, expr: &Expr) -> Type {
        self.type_of(self.exprs[expr.id])
    }

    pub fn global(&self, n: usize) -> Type {
        self.type_of(self.globals[n])
    }

    pub fn local(&self, function: usize, n: usize) -> Type {
        self.type_of(self.functions[function].locals[n])
    }

    pub fn result(&self, function: usize) -> Type {
        self.type_of(self.functions[function].result)
    }

    pub fn element(&self, node: Node) -> Type {
        self.type_of(node)
    }

    pub fn is_used(&self, function: usize) -> bool {
        self.functions[function].is_used
    }

    pub fn fields(&self, record: usize) -> impl Iterator<Item = (&str, Type)> {
        let fields = self.records[record].iter();
        fields.map(|field| (&*field.name, self.type_of(field.node)))
    }

    /// Offset and type of a field
    pub fn field(&self, record: usize, name: &str) -> (i16, Type) {
        let fields = &self.records[record];
        let n = fields.iter().position(|field| &*field.name == name);
        let n = n.unwrap_or(0);
        (n as i16 * 4, self.type_of(fields[n].node))
    }

    // --- Nodes ---

    fn node(&mut self, info: Info) -> Node {
        self.nodes.push(info);
        self.nodes.len() - 1
    }

    fn unknown(&mut self, count: usize) -> Vec<Node> {
        (0..count).map(|_| self.node(Info::Unknown)).collect()
    }

    fn find(&self, mut node: Node) -> Node {
        while let Info::Link(next) = self.nodes[node] {
            node = next;
        }
        node
    }

    fn info(&self, node: Node) -> Info {
        self.nodes[self.find(node)]
    }

    fn set(&mut self, node: Node, info: Info) {
        let node = self.find(node);
        if self.nodes[node] != info {
            self.nodes[node] = info;
            self.has_changed = true;
        }
    }

    fn describe(info: Info) -> &'static str {
        match info {
            Info::Number { .. } => "a number",
            Info::Bool => "true or false",
            Info::Str => "text",
            Info::List(_) => "a list",
            Info::Record(_) => "a table with names",
            Info::Table => "a table",
            _ => "nil",
        }
    }

    fn mismatch<T>(&self, line: u32, old: Info, new: Info) -> Checked<T> {
        let (old, new) = (Self::describe(old), Self::describe(new));
        error(line, format!("this is {new}, but it was {old} elsewhere"))
    }

    /// A value gets from one place to another.
    fn flow(&mut self, line: u32, from: Node, to: Node) -> Checked<()> {
        let (from, to) = (self.find(from), self.find(to));
        if from == to {
            return Ok(());
        }
        match (self.nodes[from], self.nodes[to]) {
            (Info::Unknown, _) => {}
            (info @ (Info::Number { .. } | Info::Bool | Info::Str), Info::Unknown) => {
                self.set(to, info);
            }
            (Info::Number { is_fixed }, Info::Number { .. }) => {
                if is_fixed {
                    self.set(to, Info::Number { is_fixed });
                }
            }
            _ => return self.unify(line, from, to),
        }
        Ok(())
    }

    /// Both are the same.
    fn unify(&mut self, line: u32, a: Node, b: Node) -> Checked<()> {
        let (a, b) = (self.find(a), self.find(b));
        if a == b {
            return Ok(());
        }
        let (old, new) = (self.nodes[b], self.nodes[a]);
        self.has_changed = true;
        match (new, old) {
            (_, Info::Unknown) => self.nodes[b] = Info::Link(a),
            (Info::Unknown, _) => self.nodes[a] = Info::Link(b),
            (Info::Number { is_fixed: x }, Info::Number { is_fixed: y }) => {
                self.nodes[a] = Info::Number { is_fixed: x || y };
                self.nodes[b] = Info::Link(a);
            }
            (Info::Bool, Info::Bool) | (Info::Str, Info::Str) => self.nodes[b] = Info::Link(a),
            (Info::List(_) | Info::Record(_) | Info::Table, Info::Table) => {
                self.nodes[b] = Info::Link(a);
            }
            (Info::Table, Info::List(_) | Info::Record(_)) => self.nodes[a] = Info::Link(b),
            (Info::List(x), Info::List(y)) => {
                self.nodes[b] = Info::Link(a);
                self.unify(line, x, y)?;
            }
            (Info::Record(x), Info::Record(y)) => {
                self.nodes[b] = Info::Link(a);
                for field in std::mem::take(&mut self.records[y]) {
                    let node = self.field_node(x, &field.name, field.line, field.is_set);
                    self.unify(line, field.node, node)?;
                }
            }
            _ => return self.mismatch(line, old, new),
        }
        Ok(())
    }

    fn field_node(&mut self, record: usize, name: &Rc<str>, line: u32, is_set: bool) -> Node {
        let mut fields = self.records[record].iter_mut();
        if let Some(field) = fields.find(|field| field.name == *name) {
            field.is_set |= is_set;
            return field.node;
        }
        self.has_changed = true;
        let node = self.node(Info::Unknown);
        self.records[record].push(Field {
            name: name.clone(),
            node,
            is_set,
            line,
        });
        node
    }

    /// The table is a record. Gives nothing if it is not known at all yet.
    fn as_record(&mut self, line: u32, node: Node) -> Checked<Option<usize>> {
        match self.info(node) {
            Info::Unknown => Ok(None),
            Info::Record(n) => Ok(Some(n)),
            Info::Table => {
                self.records.push(Vec::new());
                let n = self.records.len() - 1;
                self.set(node, Info::Record(n));
                Ok(Some(n))
            }
            Info::List(_) => error(line, "this is a list: use a number in `[ ]`, not a name"),
            other => {
                let other = Self::describe(other);
                error(line, format!("only a table has names, and this is {other}"))
            }
        }
    }

    /// The same for the type of what is in a list
    fn as_list(&mut self, line: u32, node: Node) -> Checked<Option<Node>> {
        match self.info(node) {
            Info::Unknown => Ok(None),
            Info::List(element) => Ok(Some(element)),
            Info::Table => {
                let element = self.node(Info::Unknown);
                self.set(node, Info::List(element));
                Ok(Some(element))
            }
            Info::Record(_) => error(line, "this table has names, so it is not a list"),
            other => {
                let other = Self::describe(other);
                error(line, format!("this has to be a list, and it is {other}"))
            }
        }
    }

    // --- Statements ---

    fn block(&mut self, block: &'a Block) -> Checked<()> {
        block.iter().try_for_each(|stmt| self.statement(stmt))
    }

    fn statement(&mut self, stmt: &'a Stmt) -> Checked<()> {
        match &stmt.kind {
            StmtKind::Assign(targets, values) => {
                for (target, value) in targets.iter().zip(values) {
                    let from = self.value(value)?;
                    let to = self.target(target)?;
                    self.flow(value.line, from, to)?;
                }
                Ok(())
            }
            StmtKind::OpAssign(target, op, value) => {
                let old = self.value(target)?;
                let right = self.value(value)?;
                let result = self.binary(stmt.line, *op, old, right, value)?;
                self.flow(stmt.line, result, old)
            }
            StmtKind::Expr(expr) => self.check_expr(expr).map(|_| ()),
            StmtKind::If(arms, other) => {
                for (cond, body) in arms {
                    self.check_expr(cond)?;
                    self.block(body)?;
                }
                other.as_ref().map_or(Ok(()), |body| self.block(body))
            }
            StmtKind::While(cond, body) => {
                self.check_expr(cond)?;
                self.block(body)
            }
            StmtKind::Repeat(body, cond) => {
                self.block(body)?;
                self.check_expr(cond).map(|_| ())
            }
            StmtKind::For {
                var,
                limit,
                start,
                end,
                step,
                body,
            } => {
                if !matches!(step.kind, ExprKind::Int(n) | ExprKind::Fixed(n) if n != 0) {
                    return error(step.line, "the step of `for` has to be a number, not 0");
                }
                let var = self.functions[self.current].locals[*var];
                let limit = self.functions[self.current].locals[*limit];
                for expr in [start, step] {
                    let node = self.number(expr)?;
                    self.flow(expr.line, node, var)?;
                }
                let end_node = self.number(end)?;
                self.flow(end.line, end_node, limit)?;
                // Both are compared with each other.
                self.flow(end.line, var, limit)?;
                self.block(body)
            }
            StmtKind::Each {
                index,
                value,
                list,
                source,
                body,
            } => {
                let locals = &self.functions[self.current].locals;
                let (index, value, list) = (locals[*index], locals[*value], locals[*list]);
                self.flow(stmt.line, self.int, index)?;
                let source = self.value(source)?;
                self.flow(stmt.line, source, list)?;
                if let Some(element) = self.as_list(stmt.line, source)? {
                    self.flow(stmt.line, element, value)?;
                }
                self.block(body)
            }
            StmtKind::Return(value) => {
                let Some(value) = value else {
                    return Ok(());
                };
                if self.current == 0 {
                    return error(stmt.line, "`return` is only for functions");
                }
                self.functions[self.current].has_result = true;
                let node = self.value(value)?;
                let result = self.functions[self.current].result;
                self.flow(value.line, node, result)
            }
            StmtKind::Break => Ok(()),
        }
    }

    fn target(&mut self, target: &'a Expr) -> Checked<Node> {
        let node = match &target.kind {
            ExprKind::Var(Var::Global(n)) => {
                if !self.is_set[*n] {
                    self.is_set[*n] = true;
                    self.has_changed = true;
                }
                self.globals[*n]
            }
            ExprKind::Var(Var::Local(n)) => self.functions[self.current].locals[*n],
            ExprKind::Field(object, name) => {
                let object = self.value(object)?;
                match self.as_record(target.line, object)? {
                    Some(record) => self.field_node(record, name, target.line, true),
                    None => self.exprs[target.id],
                }
            }
            _ => return self.check_expr(target),
        };
        self.exprs[target.id] = node;
        Ok(node)
    }

    // --- Expressions ---

    /// An expression that has to have a value
    fn value(&mut self, expr: &'a Expr) -> Checked<Node> {
        let node = self.check_expr(expr)?;
        if let ExprKind::Call(name, _) = &expr.kind {
            let own = self.function(name);
            let gives = match (own, builtins::find(name)) {
                // It may be found later in this pass.
                (Some(n), _) => self.functions[n].has_result || self.gives_something(n),
                (None, Some(builtin)) => builtin.gives != Gives::Nothing,
                _ => name.as_ref() != "add",
            };
            if !gives {
                return error(expr.line, format!("`{name}` gives nothing back"));
            }
        }
        Ok(node)
    }

    fn gives_something(&self, function: usize) -> bool {
        fn search(block: &Block) -> bool {
            block.iter().any(|stmt| match &stmt.kind {
                StmtKind::Return(value) => value.is_some(),
                StmtKind::If(arms, other) => {
                    arms.iter().any(|(_, body)| search(body)) || other.as_ref().is_some_and(search)
                }
                StmtKind::While(_, body)
                | StmtKind::Repeat(body, _)
                | StmtKind::For { body, .. }
                | StmtKind::Each { body, .. } => search(body),
                _ => false,
            })
        }
        search(&self.program.functions[function].body)
    }

    /// An expression that has to be a number, if it is known
    fn number(&mut self, expr: &'a Expr) -> Checked<Node> {
        let node = self.value(expr)?;
        match self.info(node) {
            Info::Number { .. } | Info::Unknown => Ok(node),
            Info::Str => error(expr.line, "this is text, not a number (`..` joins text)"),
            other => {
                let other = Self::describe(other);
                error(
                    expr.line,
                    format!("this has to be a number, and it is {other}"),
                )
            }
        }
    }

    fn is_fixed(&self, node: Node) -> bool {
        self.info(node) == Info::Number { is_fixed: true }
    }

    fn function(&self, name: &str) -> Option<usize> {
        let functions = &self.program.functions;
        functions
            .iter()
            .position(|f| &*f.name == name)
            .filter(|n| *n > 0)
    }

    fn check_expr(&mut self, expr: &'a Expr) -> Checked<Node> {
        let line = expr.line;
        let node = match &expr.kind {
            ExprKind::Nil => self.exprs[expr.id],
            ExprKind::Bool(_) => self.boolean,
            ExprKind::Int(_) => self.int,
            ExprKind::Fixed(_) => self.fixed,
            // In the library a text is its address.
            ExprKind::Str(_) if self.is_library => self.int,
            ExprKind::Str(_) => self.string,
            ExprKind::Var(Var::Local(n)) => self.functions[self.current].locals[*n],
            ExprKind::Var(Var::Global(n)) => {
                let name = &self.program.globals[*n];
                let is_set = self.is_ever_set(*n);
                if !is_set && &**name == "pi" {
                    self.fixed
                } else if !is_set && self.names.tunes.iter().any(|tune| tune == &**name) {
                    self.string
                } else if is_set {
                    self.globals[*n]
                } else if self.function(name).is_some() || builtins::find(name).is_some() {
                    return error(line, format!("write `{name}()` to call the function"));
                } else {
                    return error(line, format!("nothing ever sets the variable `{name}`"));
                }
            }
            ExprKind::Field(object, name) => {
                let object = self.value(object)?;
                match self.as_record(line, object)? {
                    Some(record) => self.field_node(record, name, line, false),
                    None => self.exprs[expr.id],
                }
            }
            ExprKind::Index(object, key) => {
                let object = self.value(object)?;
                self.number(key)?;
                match self.as_list(line, object)? {
                    Some(element) => element,
                    None => self.exprs[expr.id],
                }
            }
            ExprKind::Table(fields) => self.table(expr, fields)?,
            ExprKind::Call(name, args) => self.call(expr, name, args)?,
            ExprKind::Bin(op, left, right) => {
                let (a, b) = (self.value(left)?, self.value(right)?);
                self.binary(line, *op, a, b, right)?
            }
            ExprKind::And(left, right) => {
                self.value(left)?;
                let right = self.value(right)?;
                self.flow(line, right, self.exprs[expr.id])?;
                self.exprs[expr.id]
            }
            ExprKind::Or(left, right) => {
                let left_node = self.value(left)?;
                let right = self.value(right)?;
                let result = self.own(expr);
                self.flow(line, left_node, result)?;
                self.flow(line, right, result)?;
                result
            }
            ExprKind::Not(value) => {
                self.value(value)?;
                self.boolean
            }
            ExprKind::Neg(value) => self.number(value)?,
            ExprKind::Len(value) => {
                let node = self.value(value)?;
                if self.info(node) != Info::Str {
                    self.as_list(line, node)?;
                }
                self.int
            }
        };
        self.exprs[expr.id] = node;
        Ok(node)
    }

    /// The node that belongs to an expression from the beginning
    fn own(&self, expr: &Expr) -> Node {
        self.exprs[expr.id]
    }

    fn is_ever_set(&self, global: usize) -> bool {
        // The code that sets it can come later, or be in a function that is not used.
        self.is_set[global]
            || {
                fn search(block: &Block, global: usize) -> bool {
                    block.iter().any(|stmt| match &stmt.kind {
                    StmtKind::Assign(targets, _) => targets.iter().any(
                        |target| matches!(target.kind, ExprKind::Var(Var::Global(n)) if n == global),
                    ),
                    StmtKind::If(arms, other) => {
                        arms.iter().any(|(_, body)| search(body, global))
                            || other.as_ref().is_some_and(|body| search(body, global))
                    }
                    StmtKind::While(_, body)
                    | StmtKind::Repeat(body, _)
                    | StmtKind::For { body, .. }
                    | StmtKind::Each { body, .. } => search(body, global),
                    _ => false,
                })
                }
                let functions = &self.program.functions;
                functions
                    .iter()
                    .any(|function| search(&function.body, global))
            }
    }

    fn table(&mut self, expr: &'a Expr, fields: &'a [(Key, Expr)]) -> Checked<Node> {
        let node = self.own(expr);
        if self.info(node) == Info::Unknown {
            self.set(node, Info::Table);
        }
        let has_names = |(key, _): &(Key, Expr)| matches!(key, Key::Name(_));
        let is_record = fields.iter().any(has_names);
        if is_record && !fields.iter().all(has_names) {
            let message = "a table has either names or a list of values, not both";
            return error(expr.line, message);
        }
        for (key, value) in fields {
            let from = self.value(value)?;
            let to = match key {
                Key::Name(name) => {
                    let record = self.as_record(value.line, node)?;
                    record.map(|record| self.field_node(record, name, value.line, true))
                }
                _ => self.as_list(value.line, node)?,
            };
            if let Some(to) = to {
                self.flow(value.line, from, to)?;
            }
        }
        Ok(node)
    }

    fn binary(
        &mut self,
        line: u32,
        op: BinOp,
        left: Node,
        right: Node,
        right_expr: &Expr,
    ) -> Checked<Node> {
        let infos = [left, right].map(|node| self.info(node));
        let is_fixed = self.is_fixed(left) || self.is_fixed(right);
        let number = if is_fixed { self.fixed } else { self.int };
        match op {
            BinOp::Eq | BinOp::Ne => {
                let same = match infos {
                    [Info::Unknown, _] | [_, Info::Unknown] => true,
                    [a, b] => std::mem::discriminant(&a) == std::mem::discriminant(&b),
                };
                if !same {
                    let [a, b] = infos.map(Self::describe);
                    return error(line, format!("{a} is never the same as {b}"));
                }
                return Ok(self.boolean);
            }
            BinOp::Concat => {
                for info in infos {
                    if matches!(info, Info::List(_) | Info::Record(_) | Info::Table) {
                        return error(line, "a table cannot be joined to text");
                    }
                }
                return Ok(self.string);
            }
            _ => {}
        }
        for info in infos {
            match info {
                Info::Unknown | Info::Number { .. } => {}
                Info::Str if op == BinOp::Add => {
                    return error(line, "use `..` to join text, not `+`");
                }
                other => {
                    let other = Self::describe(other);
                    return error(line, format!("this needs numbers, and one is {other}"));
                }
            }
        }
        match op {
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => Ok(self.boolean),
            BinOp::Div => Ok(self.fixed),
            BinOp::IntDiv => Ok(self.int),
            BinOp::Pow => match right_expr.kind {
                ExprKind::Int(0..=30) => Ok(if self.is_fixed(left) {
                    self.fixed
                } else {
                    self.int
                }),
                _ => error(line, "after `^` comes a whole number from 0 to 30"),
            },
            _ => Ok(number),
        }
    }

    // --- Calls ---

    fn call(&mut self, expr: &'a Expr, name: &str, args: &'a [Expr]) -> Checked<Node> {
        let line = expr.line;
        if let Some(n) = self.function(name) {
            if !self.functions[n].is_used {
                self.functions[n].is_used = true;
                self.has_changed = true;
            }
            let params = self.program.functions[n].params;
            if args.len() > params {
                return error(line, format!("`{name}` takes {params}, not {}", args.len()));
            }
            for (i, arg) in args.iter().enumerate() {
                let from = self.value(arg)?;
                self.flow(arg.line, from, self.functions[n].locals[i])?;
            }
            return Ok(self.functions[n].result);
        }
        if self.is_library {
            for arg in args {
                self.value(arg)?;
            }
            let system = SYSTEM.iter().find(|(system, _)| *system == name);
            if system.is_some_and(|(_, count)| *count != args.len()) {
                return error(line, format!("`{name}` is called in a wrong way"));
            }
            if system.is_some() || self.names.assembly.contains(&name) {
                return Ok(self.int);
            }
        }
        if name == "sort" {
            let [list] = args else {
                return error(line, "`sort` takes one list");
            };
            let node = self.value(list)?;
            if let Some(element) = self.as_list(line, node)? {
                if !matches!(self.info(element), Info::Number { .. } | Info::Unknown) {
                    return error(line, "`sort` is only for lists of numbers");
                }
            }
            return Ok(self.int);
        }
        if SPECIAL.contains(&name) {
            return self.special(expr, name, args);
        }
        let Some(builtin) = builtins::find(name) else {
            return error(line, self.unknown_function(name));
        };
        if args.len() > builtin.params.len() {
            let most = builtin.params.len();
            return error(line, format!("`{name}` takes at most {most} values"));
        }
        for (i, param) in builtin.params.iter().enumerate() {
            let Some(arg) = args.get(i) else {
                if param.default.is_none() {
                    return error(line, format!("`{name}` also needs `{}`", param.name));
                }
                continue;
            };
            let node = self.value(arg)?;
            let info = self.info(node);
            let is_right = match param.kind {
                Kind::Int | Kind::Fixed => matches!(info, Info::Number { .. }),
                Kind::Pitch => match &arg.kind {
                    ExprKind::Str(text) => {
                        if builtins::note(text).is_none() {
                            let message = format!("`{text}` is not a note, such as C4 or F#3");
                            return error(arg.line, message);
                        }
                        true
                    }
                    _ => matches!(info, Info::Number { .. }),
                },
                Kind::Bool => info == Info::Bool,
                Kind::Str => info == Info::Str,
                kind => {
                    self.names.number(kind, arg)?;
                    true
                }
            };
            if !is_right && info != Info::Unknown {
                let wanted = match param.kind {
                    Kind::Bool => "true or false",
                    Kind::Str => "text",
                    _ => "a number",
                };
                let param = param.name;
                let found = Self::describe(info);
                let message = format!("`{param}` of `{name}` has to be {wanted}, not {found}");
                return error(arg.line, message);
            }
        }
        Ok(match builtin.gives {
            Gives::Nothing | Gives::Int => self.int,
            Gives::Fixed => self.fixed,
            Gives::Bool => self.boolean,
            Gives::Str => self.string,
        })
    }

    fn unknown_function(&self, name: &str) -> String {
        match name {
            "pairs" | "next" => "there is no `pairs`: use `ipairs` with a list".into(),
            "tostring" => "there is no `tostring`: use `str`".into(),
            "rectf" | "rect_fill" => "there is no such function: use `rectfill`".into(),
            _ => {
                let own = self.program.functions.iter().map(|f| &*f.name);
                let all = own.chain(builtins::BUILTINS.iter().map(|b| b.name));
                let all = all.chain(SPECIAL).filter(|other| !other.is_empty());
                // A longer name can have more mistakes.
                let most = name.len().min(8) / 4;
                let near = all.min_by_key(|other| distance(name, other));
                match near.filter(|other| distance(name, other) <= most) {
                    Some(other) => format!("there is no function `{name}`: is it `{other}`?"),
                    None => format!("there is no function `{name}`"),
                }
            }
        }
    }

    fn special(&mut self, expr: &'a Expr, name: &str, args: &'a [Expr]) -> Checked<Node> {
        let line = expr.line;
        let counts = match name {
            "min" | "max" => 2..=8,
            "mid" => 3..=3,
            "add" => 2..=3,
            "remove" => 1..=2,
            _ => 1..=1,
        };
        if !counts.contains(&args.len()) {
            let count = counts.start();
            let s = if *count == 1 { "" } else { "s" };
            return error(line, format!("`{name}` needs {count} value{s}"));
        }
        match name {
            "add" | "remove" => {
                let list = self.value(&args[0])?;
                let element = self.as_list(line, list)?;
                let numbers = if name == "add" {
                    &args[2..]
                } else {
                    &args[1..]
                };
                for number in numbers {
                    self.number(number)?;
                }
                let Some(element) = element else {
                    return Ok(self.own(expr));
                };
                if name == "add" {
                    let value = self.value(&args[1])?;
                    self.flow(args[1].line, value, element)?;
                }
                Ok(element)
            }
            "str" => {
                let value = self.value(&args[0])?;
                if matches!(self.info(value), Info::List(_) | Info::Record(_)) {
                    return error(line, "a table cannot become text");
                }
                Ok(self.string)
            }
            _ => {
                let mut is_fixed = false;
                for arg in args {
                    let node = self.number(arg)?;
                    is_fixed |= self.is_fixed(node);
                }
                let is_whole = matches!(name, "flr" | "ceil" | "sgn");
                Ok(if is_fixed && !is_whole {
                    self.fixed
                } else {
                    self.int
                })
            }
        }
    }
}

/// How many letters are different
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let change = corner + (x != *y) as usize;
            corner = row[j + 1];
            row[j + 1] = change.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
