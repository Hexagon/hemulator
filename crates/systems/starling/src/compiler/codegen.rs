//! Makes 68000 code of a checked program
//!
//! The code is simple: a value is worked out in `D0`, with `D1`, `A0` and `A1` to help.
//! The local variables that are used most are in `D2`-`D7` and `A2`-`A5`, the others on
//! the stack. Functions are called as in C: arguments from right to left on the stack,
//! each as a long, and the result in `D0`.

use super::asm::*;
use super::ast::*;
use super::builtins::{self, Gives, Kind, NONE};
use super::types::{Type, Types, SYSTEM};
use super::{CompileError, Names};
use std::collections::HashMap;
use std::rc::Rc;

/// Bytes of the head of an object, see `library/memory.s16`
pub const PI: i32 = 205_887;

type Done = Result<(), CompileError>;

/// Where the parts of the library are
pub type Symbols = HashMap<String, Label>;

pub struct Codegen<'a> {
    pub asm: &'a mut Asm,
    program: &'a Program,
    types: &'a Types<'a>,
    names: &'a Names,
    symbols: &'a Symbols,
    /// Address of the first global variable
    globals: u32,
    /// Values of the variables that never change
    constants: Vec<Option<i32>>,
    pub functions: Vec<Label>,
    strings: Vec<(Rc<str>, Label)>,
    /// Addresses with their lines, for messages
    pub lines: Vec<(u32, u32)>,
    is_library: bool,

    // The current function
    function: usize,
    places: Vec<Ea>,
    exit: Label,
    breaks: Vec<Label>,
}

/// Input of [`Codegen::new`] that stays the same for a program
pub struct Input<'a> {
    pub program: &'a Program,
    pub types: &'a Types<'a>,
    pub names: &'a Names,
    pub symbols: &'a Symbols,
    pub globals: u32,
    pub is_library: bool,
}

/// How often variables are used, and how often to reach something behind them
#[derive(Default, Clone, Copy)]
struct Use {
    count: u64,
    as_base: u64,
}

impl<'a> Codegen<'a> {
    pub fn new(asm: &'a mut Asm, input: Input<'a>) -> Self {
        let exit = asm.label();
        let program = input.program;
        let functions = program.functions.iter().map(|_| asm.label()).collect();
        let mut codegen = Self {
            asm,
            program,
            types: input.types,
            names: input.names,
            symbols: input.symbols,
            globals: input.globals,
            constants: vec![None; program.globals.len()],
            functions,
            strings: Vec::new(),
            lines: Vec::new(),
            is_library: input.is_library,
            function: 0,
            places: Vec::new(),
            exit,
            breaks: Vec::new(),
        };
        codegen.find_constants();
        codegen
    }

    /// All functions that are used, and then the texts
    pub fn compile(&mut self) -> Done {
        for n in 0..self.program.functions.len() {
            if self.types.is_used(n) {
                self.function(n)?;
            }
        }
        self.asm.align();
        for (text, label) in std::mem::take(&mut self.strings) {
            self.asm.align();
            self.asm.bind(label);
            self.asm.bytes(text.as_bytes());
            self.asm.bytes(&[0]);
        }
        self.asm.align();
        Ok(())
    }

    /// Addresses of the global variables that are pointers
    pub fn pointers(&self) -> Vec<u32> {
        let globals = 0..self.program.globals.len();
        let pointers = globals.filter(|n| self.types.global(*n).is_pointer());
        pointers.map(|n| self.global_address(n)).collect()
    }

    fn global_address(&self, n: usize) -> u32 {
        self.globals + n as u32 * 4
    }

    /// Variables that get a number once, outside of the functions
    fn find_constants(&mut self) {
        let mut counts = vec![0; self.program.globals.len()];
        for function in &self.program.functions {
            each_statement(&function.body, &mut |stmt, _| {
                let mut count = |target: &Expr| {
                    if let ExprKind::Var(Var::Global(n)) = target.kind {
                        counts[n] += 1;
                    }
                };
                match &stmt.kind {
                    StmtKind::Assign(targets, _) => targets.iter().for_each(count),
                    StmtKind::OpAssign(target, _, _) => count(target),
                    _ => {}
                }
            });
        }
        for stmt in &self.program.functions[0].body {
            let StmtKind::Assign(targets, values) = &stmt.kind else {
                continue;
            };
            for (target, value) in targets.iter().zip(values) {
                if let ExprKind::Var(Var::Global(n)) = target.kind {
                    if counts[n] == 1 && !matches!(value.kind, ExprKind::Nil) {
                        self.constants[n] = self.constant(value, self.types.global(n));
                    }
                }
            }
        }
    }

    // --- Functions ---

    fn function(&mut self, n: usize) -> Done {
        let types = self.types;
        let function = &self.program.functions[n];
        self.function = n;
        self.exit = self.asm.label();
        let count = function.locals.len();
        let mut uses = vec![Use::default(); count];
        count_uses(&function.body, &mut uses);
        // The places on the stack: parameters are there already.
        self.places.clear();
        let mut size = 0;
        for i in 0..count {
            self.places.push(if i < function.params {
                Off(8 + 4 * i as i16, 6)
            } else {
                size += 4;
                Off(-(size as i16), 6)
            });
        }
        if size > 0x4000 {
            return Err(CompileError {
                line: function.line,
                message: "this function has too many variables".into(),
            });
        }
        // The most used ones get registers.
        let mut order: Vec<usize> = (0..count).filter(|i| uses[*i].count > 1).collect();
        order.sort_by_key(|i| std::cmp::Reverse(uses[*i].count));
        let (mut data, mut address) = (2..=7, 2..=5);
        let mut saved = 0u16;
        let mut loads = Vec::new();
        for i in order {
            let is_base = uses[i].as_base * 2 >= uses[i].count;
            let next_address = |address: &mut std::ops::RangeInclusive<u8>| address.next().map(A);
            let register = if is_base {
                next_address(&mut address).or_else(|| data.next().map(D))
            } else {
                data.next().map(D)
            };
            let Some(register) = register else {
                continue;
            };
            saved |= match register {
                D(n) => 1 << n,
                A(n) => 0x100 << n,
                _ => 0,
            };
            if i < function.params {
                loads.push((self.places[i], register));
            }
            self.places[i] = register;
        }
        self.asm.align();
        self.asm.bind(self.functions[n]);
        self.lines.push((self.asm.here(), function.line));
        self.asm.link(6, size);
        if n != 0 && !self.is_library && self.calls_itself(n) {
            let label = self.symbol("__stack_full");
            let fine = self.asm.label();
            self.asm
                .op(Op::Cmp, L, Imm(super::STACK_LIMIT as i32), A(SP));
            self.asm.branch(Cond::Cc, fine);
            self.asm.call(label);
            self.asm.bind(fine);
        }
        if saved != 0 {
            self.asm.push_all(saved);
        }
        for (from, to) in loads {
            self.asm.mov(L, from, to);
        }
        if n == 0 && !self.is_library {
            self.clear_globals();
        }
        self.block(&function.body)?;
        let exit = self.exit;
        self.asm.bind(exit);
        if saved != 0 {
            self.asm.pop_all(saved);
        }
        self.asm.unlk(6);
        self.asm.rts();
        debug_assert!(types.is_used(n));
        Ok(())
    }

    /// A variable is `nil` until it gets a value.
    fn clear_globals(&mut self) {
        for n in 0..self.program.globals.len() {
            if self.constants[n].is_none() {
                let nil = self.types.global(n).nil();
                let address = self.global_address(n);
                self.asm.mov(L, Imm(nil), Abs(address));
            }
        }
    }

    /// The function can get back to itself through the functions that it calls.
    fn calls_itself(&self, n: usize) -> bool {
        let mut seen = vec![false; self.program.functions.len()];
        let mut left = vec![n];
        while let Some(caller) = left.pop() {
            let mut found = false;
            each_call(&self.program.functions[caller].body, &mut |name| {
                if let Some(callee) = self.find_function(name) {
                    found |= callee == n;
                    if !seen[callee] {
                        seen[callee] = true;
                        left.push(callee);
                    }
                }
            });
            if found {
                return true;
            }
        }
        false
    }

    fn find_function(&self, name: &str) -> Option<usize> {
        let functions = &self.program.functions;
        functions
            .iter()
            .skip(1)
            .position(|f| &*f.name == name)
            .map(|n| n + 1)
    }

    fn symbol(&self, name: &str) -> Label {
        *self
            .symbols
            .get(name)
            .unwrap_or_else(|| panic!("the library has no `{name}`"))
    }

    fn call_library(&mut self, name: &str) {
        let label = self.symbol(name);
        self.asm.call(label);
    }

    // --- Values without code ---

    /// The value as a type, if it never changes
    fn constant(&self, expr: &Expr, to: Type) -> Option<i32> {
        let (val, is_fixed) = match &expr.kind {
            ExprKind::Nil => return Some(to.nil()),
            ExprKind::Bool(val) => return Some(*val as i32),
            ExprKind::Int(val) => (*val, false),
            ExprKind::Fixed(val) => (*val, true),
            ExprKind::Var(Var::Global(n)) => match self.constants[*n] {
                Some(val) => (val, self.types.global(*n) == Type::Fixed),
                None if self.is_pi(*n) => (PI, true),
                None => return None,
            },
            ExprKind::Neg(value) => {
                let own = self.types.expr(value);
                (
                    self.constant(value, own)?.wrapping_neg(),
                    own == Type::Fixed,
                )
            }
            ExprKind::Bin(op, left, right) => {
                let own = self.types.expr(expr);
                let (a, b) = (self.constant(left, own)?, self.constant(right, own)?);
                let val = match op {
                    BinOp::Add => a.wrapping_add(b),
                    BinOp::Sub => a.wrapping_sub(b),
                    BinOp::Mul if own == Type::Int => a.wrapping_mul(b),
                    BinOp::Mul => ((a as i64 * b as i64) >> 16) as i32,
                    BinOp::Div if b != 0 => (((a as i64) << 16) / b as i64) as i32,
                    _ => return None,
                };
                (val, own == Type::Fixed)
            }
            _ => return None,
        };
        Some(match (is_fixed, to) {
            (false, Type::Fixed) => val.wrapping_shl(16),
            (true, Type::Int) => val >> 16,
            _ => val,
        })
    }

    fn is_pi(&self, global: usize) -> bool {
        &*self.program.globals[global] == "pi" && !self.is_assigned(global)
    }

    fn is_assigned(&self, global: usize) -> bool {
        let mut found = false;
        for function in &self.program.functions {
            each_statement(&function.body, &mut |stmt, _| {
                if let StmtKind::Assign(targets, _) = &stmt.kind {
                    found |= targets
                        .iter()
                        .any(|t| matches!(t.kind, ExprKind::Var(Var::Global(n)) if n == global));
                }
            });
        }
        found
    }

    fn string(&mut self, text: &Rc<str>) -> Label {
        if let Some((_, label)) = self.strings.iter().find(|(other, _)| other == text) {
            return *label;
        }
        let label = self.asm.label();
        self.strings.push((text.clone(), label));
        label
    }

    /// An operand that has the value without any code before it
    fn simple(&mut self, expr: &Expr, to: Type) -> Option<Ea> {
        if let Some(val) = self.constant(expr, to) {
            return Some(Imm(val));
        }
        match &expr.kind {
            ExprKind::Str(text) => Some(ImmLabel(self.string(text))),
            ExprKind::Var(Var::Global(n)) => {
                let name = &self.program.globals[*n];
                let tune = self.names.tunes.iter().position(|tune| **tune == **name);
                if let (Some(tune), false) = (tune, self.is_assigned(*n)) {
                    return Some(ImmLabel(self.names.tune_labels[tune]));
                }
                let is_right = needs_nothing(self.types.global(*n), to);
                is_right.then(|| Abs(self.global_address(*n)))
            }
            ExprKind::Var(Var::Local(n)) => {
                let is_right = needs_nothing(self.types.local(self.function, *n), to);
                is_right.then(|| self.places[*n])
            }
            _ => None,
        }
    }

    /// The same, but it may load `A0`
    fn near(&mut self, expr: &Expr, to: Type) -> Option<Ea> {
        if let ExprKind::Field(object, name) = &expr.kind {
            let object_type = self.types.expr(object);
            let Type::Record(record) = object_type else {
                return None;
            };
            let (offset, own) = self.types.field(record, name);
            if !needs_nothing(own, to) {
                return None;
            }
            return match self.simple(object, object_type)? {
                A(n) => Some(Off(offset, n)),
                other => {
                    self.asm.mov(L, other, A(0));
                    Some(Off(offset, 0))
                }
            };
        }
        self.simple(expr, to)
    }

    /// Whether [`Self::near`] gives something
    fn is_near(&mut self, expr: &Expr, to: Type) -> bool {
        if let ExprKind::Field(object, name) = &expr.kind {
            let object_type = self.types.expr(object);
            let Type::Record(record) = object_type else {
                return false;
            };
            let own = self.types.field(record, name).1;
            return needs_nothing(own, to) && self.simple(object, object_type).is_some();
        }
        self.simple(expr, to).is_some()
    }

    // --- Values ---

    /// Work out a value in `D0`.
    fn value(&mut self, expr: &Expr, to: Type) -> Done {
        if let Some(ea) = self.near(expr, to) {
            self.asm.mov(L, ea, D(0));
            return Ok(());
        }
        self.raw(expr)?;
        let own = match expr.kind {
            ExprKind::And(..) | ExprKind::Or(..) => self.types.expr(expr),
            _ => self.own_type(expr),
        };
        let can_be_nil = matches!(
            expr.kind,
            ExprKind::Index(..) | ExprKind::Field(..) | ExprKind::Call(..) | ExprKind::Var(_)
        );
        self.convert(own, to, can_be_nil);
        Ok(())
    }

    fn own_type(&self, expr: &Expr) -> Type {
        self.types.expr(expr)
    }

    fn convert(&mut self, from: Type, to: Type, can_be_nil: bool) {
        match (from, to) {
            (Type::Int, Type::Fixed) if can_be_nil => {
                // `nil` stays `nil`.
                let done = self.asm.label();
                self.asm.op(Op::Cmp, L, Imm(NONE), D(0));
                self.asm.branch(Cond::Eq, done);
                self.asm.swap(0);
                self.asm.clr(W, D(0));
                self.asm.bind(done);
            }
            (Type::Int, Type::Fixed) => {
                self.asm.swap(0);
                self.asm.clr(W, D(0));
            }
            (Type::Fixed, Type::Int) => {
                self.asm.swap(0);
                self.asm.ext(L, 0);
            }
            _ => {}
        }
    }

    /// Work out a value in `D0` and put it on the stack.
    fn push(&mut self, expr: &Expr, to: Type) -> Done {
        match self.near(expr, to) {
            Some(Imm(val)) if (-0x8000..0x8000).contains(&val) => {
                self.asm.pea(Abs(val as u32));
                Ok(())
            }
            Some(ea) => {
                self.asm.mov(L, ea, PUSH);
                Ok(())
            }
            None => {
                self.value(expr, to)?;
                self.asm.mov(L, D(0), PUSH);
                Ok(())
            }
        }
    }

    /// Work out two values: the first one in `D0`, the second one in the operand.
    fn pair(&mut self, left: &Expr, right: &Expr, a: Type, b: Type) -> Result<Ea, CompileError> {
        if self.is_near(right, b) {
            self.value(left, a)?;
            return Ok(self.near(right, b).expect("it was near"));
        }
        let is_steady =
            self.constant(left, a).is_some() || matches!(left.kind, ExprKind::Var(Var::Local(_)));
        if let (true, Some(ea)) = (is_steady, self.simple(left, a)) {
            self.value(right, b)?;
            self.asm.mov(L, D(0), D(1));
            self.asm.mov(L, ea, D(0));
            return Ok(D(1));
        }
        self.push(left, a)?;
        self.value(right, b)?;
        self.asm.mov(L, D(0), D(1));
        self.asm.mov(L, POP, D(0));
        Ok(D(1))
    }

    /// Work out a value in `D0`, as the type that it has itself.
    fn raw(&mut self, expr: &Expr) -> Done {
        let own = self.own_type(expr);
        if let Some(ea) = self.simple(expr, own) {
            self.asm.mov(L, ea, D(0));
            return Ok(());
        }
        match &expr.kind {
            ExprKind::Field(object, name) => {
                if let Some(ea) = self.near(expr, own) {
                    self.asm.mov(L, ea, D(0));
                    return Ok(());
                }
                let object_type = self.types.expr(object);
                self.expect_table(object)?;
                self.value(object, object_type)?;
                self.asm.mov(L, D(0), A(0));
                if let Type::Record(record) = object_type {
                    let offset = self.types.field(record, name).0;
                    self.asm.mov(L, Off(offset, 0), D(0));
                }
                Ok(())
            }
            ExprKind::Index(object, key) => {
                self.list_and_index(object, key)?;
                self.element(own);
                Ok(())
            }
            ExprKind::Table(fields) => self.table(expr, fields),
            ExprKind::Call(name, args) => self.call(expr, name, args),
            ExprKind::Bin(op, left, right) => self.binary(expr, *op, left, right),
            ExprKind::And(left, right) => {
                let (no, done) = (self.asm.label(), self.asm.label());
                self.jump_if(left, false, no)?;
                self.value(right, own)?;
                self.asm.branch(Cond::Always, done);
                self.asm.bind(no);
                self.asm.mov(L, Imm(own.nil()), D(0));
                self.asm.bind(done);
                Ok(())
            }
            ExprKind::Or(left, right) => {
                let done = self.asm.label();
                self.value(left, own)?;
                self.asm.op(Op::Cmp, L, Imm(own.nil()), D(0));
                self.asm.branch(Cond::Ne, done);
                self.value(right, own)?;
                self.asm.bind(done);
                Ok(())
            }
            ExprKind::Not(_) => self.truth(expr),
            ExprKind::Neg(value) => {
                self.value(value, own)?;
                self.asm.neg(L, D(0));
                Ok(())
            }
            ExprKind::Len(value) => {
                let own = self.types.expr(value);
                self.value(value, own)?;
                if own == Type::Str {
                    self.asm.mov(L, D(0), PUSH);
                    self.call_library("__length");
                    self.asm.op(Op::Add, L, Imm(4), A(SP));
                } else {
                    self.asm.mov(L, D(0), A(0));
                    self.asm.mov(L, At(0), D(0));
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Get 1 or 0 of a condition.
    fn truth(&mut self, expr: &Expr) -> Done {
        let (no, done) = (self.asm.label(), self.asm.label());
        self.jump_if(expr, false, no)?;
        self.asm.mov(L, Imm(1), D(0));
        self.asm.branch(Cond::Always, done);
        self.asm.bind(no);
        self.asm.mov(L, Imm(0), D(0));
        self.asm.bind(done);
        Ok(())
    }

    // --- Lists ---

    fn expect_table(&self, expr: &Expr) -> Done {
        if self.types.expr(expr).is_pointer() {
            return Ok(());
        }
        Err(CompileError {
            line: expr.line,
            message: "this never gets a table".into(),
        })
    }

    /// Get a list in `A0` and a number for it in `D0`.
    fn list_and_index(&mut self, list: &Expr, index: &Expr) -> Done {
        let list_type = self.types.expr(list);
        self.expect_table(list)?;
        if self.simple(list, list_type).is_some() {
            self.value(index, Type::Int)?;
            let ea = self.simple(list, list_type).expect("it was simple");
            self.asm.mov(L, ea, A(0));
            return Ok(());
        }
        self.push(index, Type::Int)?;
        self.value(list, list_type)?;
        self.asm.mov(L, D(0), A(0));
        self.asm.mov(L, POP, D(0));
        Ok(())
    }

    /// Get the value `D0` of the list `A0` in `D0`, or `nil` if there is none.
    fn element(&mut self, element: Type) {
        let (none, done) = (self.asm.label(), self.asm.label());
        self.asm.op(Op::Sub, L, Imm(1), D(0));
        self.asm.op(Op::Cmp, L, At(0), D(0));
        self.asm.branch(Cond::Cc, none);
        self.asm.mov(L, Off(8, 0), A(0));
        self.asm.shift(Shift::Lsl, L, Imm(2), 0);
        self.asm.mov(L, Index(0, 0, 0), D(0));
        self.asm.branch(Cond::Always, done);
        self.asm.bind(none);
        self.asm.mov(L, Imm(element.nil()), D(0));
        self.asm.bind(done);
    }

    fn table(&mut self, expr: &Expr, fields: &[(Key, Expr)]) -> Done {
        match self.types.expr(expr) {
            Type::Record(record) => {
                let all: Vec<(String, Type)> = self
                    .types
                    .fields(record)
                    .map(|(name, own)| (name.to_string(), own))
                    .collect();
                let pointers = all
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, own))| own.is_pointer());
                let mask = pointers.fold(0u32, |mask, (n, _)| mask | 1 << n);
                self.asm.mov(L, Imm(mask as i32), PUSH);
                self.asm.pea(Abs(all.len().max(1) as u32 * 4));
                self.call_library("__new");
                self.asm.op(Op::Add, L, Imm(8), A(SP));
                self.asm.mov(L, D(0), PUSH);
                self.asm.mov(L, D(0), A(0));
                // Nothing is worked out for these, so that `A0` stays.
                let mut left = Vec::new();
                for (n, (name, own)) in all.iter().enumerate() {
                    let given = fields
                        .iter()
                        .find(|(key, _)| matches!(key, Key::Name(other) if **other == **name));
                    let ea = match given {
                        None => Some(Imm(own.nil())),
                        Some((_, value)) => self.simple(value, *own),
                    };
                    match (ea, given) {
                        (Some(ea), _) => self.asm.mov(L, ea, Off(n as i16 * 4, 0)),
                        (None, Some((_, value))) => {
                            // Until it is worked out, collecting garbage must not see it.
                            left.push((n, value, *own));
                        }
                        _ => {}
                    }
                }
                for (n, value, own) in left {
                    self.value(value, own)?;
                    self.asm.mov(L, At(SP), A(0));
                    self.asm.mov(L, D(0), Off(n as i16 * 4, 0));
                }
            }
            own => {
                let element = match own {
                    Type::List(element) => self.types.element(element),
                    _ => Type::Int,
                };
                let mut next = 0;
                let mut places = Vec::new();
                for (key, value) in fields {
                    next = match key {
                        Key::Number(n) => *n,
                        _ => next + 1,
                    };
                    places.push((next, value));
                }
                let count = places.iter().map(|(n, _)| *n).max().unwrap_or(0);
                self.asm.mov(L, Imm(element.nil()), PUSH);
                self.asm.mov(L, Imm(element.is_pointer() as i32), PUSH);
                self.asm.mov(L, Imm(count), PUSH);
                self.call_library("__new_list");
                self.asm.lea(Off(12, SP), SP);
                self.asm.mov(L, D(0), PUSH);
                for (n, value) in places {
                    self.value(value, element)?;
                    self.asm.mov(L, At(SP), A(0));
                    self.asm.mov(L, Off(8, 0), A(0));
                    let offset = (n - 1) * 4;
                    if offset >= 0x8000 {
                        self.asm.op(Op::Add, L, Imm(offset), A(0));
                        self.asm.mov(L, D(0), At(0));
                    } else {
                        self.asm.mov(L, D(0), Off(offset as i16, 0));
                    }
                }
            }
        }
        self.asm.mov(L, POP, D(0));
        Ok(())
    }

    // --- Arithmetic ---

    fn binary(&mut self, expr: &Expr, op: BinOp, left: &Expr, right: &Expr) -> Done {
        use BinOp::*;
        let own = self.types.expr(expr);
        match op {
            Eq | Ne | Lt | Le | Gt | Ge => return self.truth(expr),
            Concat => {
                self.push_text(right)?;
                self.push_text(left)?;
                self.call_library("__join");
                self.asm.op(Op::Add, L, Imm(8), A(SP));
                return Ok(());
            }
            Pow => {
                let count = self.constant(right, Type::Int).unwrap_or(1);
                if count == 0 {
                    let one = if own == Type::Fixed { 0x1_0000 } else { 1 };
                    self.asm.mov(L, Imm(one), D(0));
                    return Ok(());
                }
                self.value(left, own)?;
                self.asm.mov(L, D(0), PUSH);
                for _ in 1..count {
                    self.asm.mov(L, At(SP), D(1));
                    self.call_library(if own == Type::Fixed {
                        "__mulf"
                    } else {
                        "__mul"
                    });
                }
                self.asm.op(Op::Add, L, Imm(4), A(SP));
                return Ok(());
            }
            _ => {}
        }
        let (a, b) = (self.types.expr(left), self.types.expr(right));
        let is_mixed = a == Type::Fixed || b == Type::Fixed;
        let both = if is_mixed { Type::Fixed } else { Type::Int };
        match op {
            Add | Sub => {
                let ea = self.pair(left, right, own, own)?;
                let op = if op == Add { Op::Add } else { Op::Sub };
                self.asm.op(op, L, ea, D(0));
            }
            Mul => {
                // A power of two is a shift.
                for (x, y) in [(left, right), (right, left)] {
                    if let Some(n) = self.shift_of(y) {
                        self.value(x, own)?;
                        self.shift(n);
                        return Ok(());
                    }
                }
                if a == Type::Fixed && b == Type::Fixed {
                    let ea = self.pair(left, right, a, b)?;
                    self.second(ea);
                    self.call_library("__mulf");
                } else {
                    // A whole number does not move the point.
                    let ea = self.pair(left, right, a, b)?;
                    self.second(ea);
                    self.call_library("__mul");
                }
            }
            Div => {
                if let Some(n) = self.shift_of(right) {
                    self.value(left, Type::Fixed)?;
                    self.shift(-n);
                    return Ok(());
                }
                if a == Type::Fixed && b != Type::Fixed {
                    let ea = self.pair(left, right, a, b)?;
                    self.second(ea);
                    self.call_library("__div");
                } else {
                    let ea = self.pair(left, right, both, both)?;
                    self.second(ea);
                    self.call_library("__divf");
                }
            }
            IntDiv => {
                if let (Some(n), true) = (self.shift_of(right), n_is_positive(self.shift_of(right)))
                {
                    self.value(left, a)?;
                    self.shift(-n);
                    self.convert(a, Type::Int, false);
                    return Ok(());
                }
                let ea = self.pair(left, right, both, both)?;
                self.second(ea);
                self.call_library("__floor_div");
            }
            Mod => {
                if let (Type::Int, Some(n)) = (both, self.shift_of(right)) {
                    if n >= 0 {
                        self.value(left, both)?;
                        self.asm.op(Op::And, L, Imm((1 << n) - 1), D(0));
                        return Ok(());
                    }
                }
                let ea = self.pair(left, right, both, both)?;
                self.second(ea);
                self.call_library("__mod");
            }
            _ => {}
        }
        Ok(())
    }

    /// Get the second operand in `D1`.
    fn second(&mut self, ea: Ea) {
        if ea != D(1) {
            self.asm.mov(L, ea, D(1));
        }
    }

    /// n, if the value is always 2 to the power of n
    fn shift_of(&self, expr: &Expr) -> Option<i32> {
        let val = self.constant(expr, Type::Fixed)?;
        let is_int = self.constant(expr, Type::Int)?;
        if self.types.expr(expr) == Type::Int {
            return (is_int > 0 && is_int.count_ones() == 1)
                .then(|| is_int.trailing_zeros() as i32);
        }
        (val > 0 && val.count_ones() == 1).then(|| val.trailing_zeros() as i32 - 16)
    }

    /// Shift `D0`, to the left if the number is positive.
    fn shift(&mut self, count: i32) {
        let shift = if count > 0 { Shift::Lsl } else { Shift::Asr };
        let mut left = count.abs();
        if left >= 16 && count > 0 {
            self.asm.swap(0);
            self.asm.clr(W, D(0));
            left -= 16;
        } else if left >= 16 {
            self.asm.swap(0);
            self.asm.ext(L, 0);
            left -= 16;
        }
        while left > 0 {
            let part = left.min(8);
            self.asm.shift(shift, L, Imm(part), 0);
            left -= part;
        }
    }

    fn push_text(&mut self, expr: &Expr) -> Done {
        let own = self.types.expr(expr);
        let function = match own {
            Type::Str => return self.push(expr, own),
            Type::Fixed => "__text_of_fixed",
            Type::Bool => "__text_of_bool",
            _ => "__text_of_int",
        };
        self.push(expr, own)?;
        self.call_library(function);
        self.asm.mov(L, D(0), At(SP));
        Ok(())
    }

    // --- Conditions ---

    /// Jump if the condition is what `when` says.
    fn jump_if(&mut self, expr: &Expr, when: bool, to: Label) -> Done {
        match &expr.kind {
            ExprKind::Bool(val) => {
                if *val == when {
                    self.asm.branch(Cond::Always, to);
                }
                return Ok(());
            }
            ExprKind::Not(value) => return self.jump_if(value, !when, to),
            ExprKind::And(left, right) | ExprKind::Or(left, right) => {
                let stops_with = matches!(expr.kind, ExprKind::Or(..));
                if stops_with == when {
                    self.jump_if(left, when, to)?;
                    return self.jump_if(right, when, to);
                }
                let past = self.asm.label();
                self.jump_if(left, stops_with, past)?;
                self.jump_if(right, when, to)?;
                self.asm.bind(past);
                return Ok(());
            }
            ExprKind::Bin(op, left, right) => {
                let cond = match op {
                    BinOp::Eq => Cond::Eq,
                    BinOp::Ne => Cond::Ne,
                    BinOp::Lt => Cond::Lt,
                    BinOp::Le => Cond::Le,
                    BinOp::Gt => Cond::Gt,
                    BinOp::Ge => Cond::Ge,
                    _ => return self.jump_if_value(expr, when, to),
                };
                let cond = self.compare(left, right, cond)?;
                let cond = if when { cond } else { cond.opposite() };
                self.asm.branch(cond, to);
                return Ok(());
            }
            _ => {}
        }
        self.jump_if_value(expr, when, to)
    }

    /// Everything but `nil` and `false` is true.
    fn jump_if_value(&mut self, expr: &Expr, when: bool, to: Label) -> Done {
        let own = self.types.expr(expr);
        self.value(expr, own)?;
        if own.nil() == 0 {
            self.asm.tst(L, D(0));
        } else {
            self.asm.op(Op::Cmp, L, Imm(own.nil()), D(0));
        }
        self.asm.branch(if when { Cond::Ne } else { Cond::Eq }, to);
        Ok(())
    }

    /// Compare two values. Gives the condition to look at.
    fn compare(&mut self, left: &Expr, right: &Expr, cond: Cond) -> Result<Cond, CompileError> {
        let (mut a, mut b) = (self.types.expr(left), self.types.expr(right));
        if matches!(left.kind, ExprKind::Nil) {
            a = b;
        }
        if matches!(right.kind, ExprKind::Nil) {
            b = a;
        }
        if a == Type::Str && b == Type::Str {
            let is_nil = |expr: &Expr| matches!(expr.kind, ExprKind::Nil);
            if !is_nil(left) && !is_nil(right) {
                self.push(right, b)?;
                self.push(left, a)?;
                self.call_library("__same");
                self.asm.op(Op::Add, L, Imm(8), A(SP));
                self.asm.tst(L, D(0));
                return Ok(cond.opposite());
            }
        }
        let both = if a == Type::Fixed || b == Type::Fixed {
            Type::Fixed
        } else {
            a
        };
        if let Some(val) = self.constant(right, both) {
            // A number can be compared with a register or with memory.
            if let Some(ea) = self.near(left, both) {
                match ea {
                    Imm(_) | ImmLabel(_) => self.asm.mov(L, ea, D(0)),
                    A(_) => {
                        self.asm.op(Op::Cmp, L, Imm(val), ea);
                        return Ok(cond);
                    }
                    _ if val == 0 => {
                        self.asm.tst(L, ea);
                        return Ok(cond);
                    }
                    _ => {
                        self.asm.op(Op::Cmp, L, Imm(val), ea);
                        return Ok(cond);
                    }
                }
            } else {
                self.value(left, both)?;
            }
            if val == 0 {
                self.asm.tst(L, D(0));
            } else {
                self.asm.op(Op::Cmp, L, Imm(val), D(0));
            }
            return Ok(cond);
        }
        let ea = self.pair(left, right, both, both)?;
        self.asm.op(Op::Cmp, L, ea, D(0));
        Ok(cond)
    }

    // --- Calls ---

    fn call(&mut self, expr: &Expr, name: &str, args: &[Expr]) -> Done {
        if let Some(n) = self.find_function(name) {
            let params = self.program.functions[n].params;
            for i in (0..params).rev() {
                let own = self.types.local(n, i);
                match args.get(i) {
                    Some(arg) => self.push(arg, own)?,
                    None => self.asm.mov(L, Imm(own.nil()), PUSH),
                }
            }
            let label = self.functions[n];
            self.asm.call(label);
            self.drop_arguments(params);
            return Ok(());
        }
        if self.is_library {
            if self.system(name, args)? {
                return Ok(());
            }
            if self.names.assembly.contains(&name) {
                for arg in args.iter().rev() {
                    self.push(arg, Type::Int)?;
                }
                self.call_library(name);
                self.drop_arguments(args.len());
                return Ok(());
            }
        }
        if self.special(expr, name, args)? {
            return Ok(());
        }
        let builtin = builtins::find(name).expect("the types were checked");
        for (i, param) in builtin.params.iter().enumerate().rev() {
            let Some(arg) = args.get(i) else {
                self.asm.mov(L, Imm(param.default.unwrap_or(NONE)), PUSH);
                continue;
            };
            match (param.kind, &arg.kind) {
                (Kind::Int, _) => self.push(arg, Type::Int)?,
                (Kind::Fixed, _) => self.push(arg, Type::Fixed)?,
                (Kind::Bool, _) => self.push(arg, Type::Bool)?,
                (Kind::Str, _) => self.push(arg, Type::Str)?,
                (Kind::Pitch, ExprKind::Str(text)) => {
                    let hertz = builtins::note(text).unwrap_or(0.0);
                    self.asm.mov(L, Imm(hertz.round() as i32), PUSH);
                }
                (Kind::Pitch, _) => self.push(arg, Type::Int)?,
                (Kind::Map | Kind::Image | Kind::Layer, _) => {
                    let n = self.names.number(param.kind, arg)? as usize;
                    let label = match param.kind {
                        Kind::Map => self.names.map_labels[n],
                        Kind::Layer => self.names.layer_labels[n],
                        _ => self.names.image_labels[n],
                    };
                    self.asm.mov(L, ImmLabel(label), PUSH);
                }
                (kind, _) => {
                    let n = self.names.number(kind, arg)?;
                    self.asm.mov(L, Imm(n), PUSH);
                }
            }
        }
        self.call_library(name);
        self.drop_arguments(builtin.params.len());
        debug_assert!(builtin.gives != Gives::Nothing || !name.is_empty());
        Ok(())
    }

    fn drop_arguments(&mut self, count: usize) {
        match count {
            0 => {}
            1 | 2 => self.asm.op(Op::Add, L, Imm(count as i32 * 4), A(SP)),
            _ => self.asm.lea(Off(count as i16 * 4, SP), SP),
        }
    }

    /// Functions that become a few instructions, for the library
    fn system(&mut self, name: &str, args: &[Expr]) -> Result<bool, CompileError> {
        if !SYSTEM.iter().any(|(system, _)| *system == name) {
            return Ok(false);
        }
        let size = match name {
            "peek8" | "poke8" => B,
            "peek16" | "poke16" => W,
            _ => L,
        };
        match name {
            "peek8" | "peek16" | "peek32" => {
                let ea = self.address(&args[0])?;
                if size == L {
                    self.asm.mov(L, ea, D(0));
                } else {
                    self.asm.mov(L, Imm(0), D(0));
                    self.asm.mov(size, ea, D(0));
                }
            }
            "poke8" | "poke16" | "poke32" => {
                if let Some(ea) = self.simple(&args[1], Type::Int) {
                    let target = self.address(&args[0])?;
                    match ea {
                        A(_) if size == B => {
                            self.asm.mov(L, ea, D(0));
                            self.asm.mov(size, D(0), target);
                        }
                        // The lower part of a long in memory is at its end.
                        Abs(at) if size != L => {
                            let add = if size == B { 3 } else { 2 };
                            self.asm.mov(size, Abs(at + add), target);
                        }
                        Off(n, a) if size != L => {
                            let add = if size == B { 3 } else { 2 };
                            self.asm.mov(size, Off(n + add, a), target);
                        }
                        _ => self.asm.mov(size, ea, target),
                    }
                } else if self.constant(&args[0], Type::Int).is_some()
                    || matches!(self.simple(&args[0], Type::Int), Some(A(_)))
                {
                    self.value(&args[1], Type::Int)?;
                    let target = self.address(&args[0])?;
                    self.asm.mov(size, D(0), target);
                } else {
                    self.push(&args[0], Type::Int)?;
                    self.value(&args[1], Type::Int)?;
                    self.asm.mov(L, POP, A(0));
                    self.asm.mov(size, D(0), At(0));
                }
            }
            "shl" | "shr" => {
                let shift = if name == "shl" {
                    Shift::Lsl
                } else {
                    Shift::Lsr
                };
                if let Some(mut left) = self.constant(&args[1], Type::Int) {
                    self.value(&args[0], Type::Int)?;
                    while left > 0 {
                        self.asm.shift(shift, L, Imm(left.min(8)), 0);
                        left -= left.min(8);
                    }
                } else {
                    let ea = self.pair(&args[0], &args[1], Type::Int, Type::Int)?;
                    self.second(ea);
                    self.asm.shift(shift, L, D(1), 0);
                }
            }
            "band" | "bor" | "bxor" => {
                let op = match name {
                    "band" => Op::And,
                    "bor" => Op::Or,
                    _ => Op::Eor,
                };
                let mut ea = self.pair(&args[0], &args[1], Type::Int, Type::Int)?;
                if matches!(ea, A(_)) || op == Op::Eor && !matches!(ea, Imm(_)) {
                    self.second(ea);
                    ea = D(1);
                }
                self.asm.op(op, L, ea, D(0));
            }
            "mul16" => {
                let ea = self.pair(&args[0], &args[1], Type::Int, Type::Int)?;
                let ea = match ea {
                    Off(n, a) => Off(n + 2, a),
                    Abs(at) => Abs(at + 2),
                    A(_) => {
                        self.second(ea);
                        D(1)
                    }
                    other => other,
                };
                self.asm.muls(ea, 0);
            }
            _ => {
                self.value(&args[0], Type::Int)?;
                self.asm.mov(L, D(0), A(0));
                self.asm.jsr(At(0));
            }
        }
        Ok(true)
    }

    /// The memory at an address. It can use `D0` and `A0`.
    fn address(&mut self, expr: &Expr) -> Result<Ea, CompileError> {
        if let Some(val) = self.constant(expr, Type::Int) {
            return Ok(Abs(val as u32));
        }
        if let ExprKind::Bin(BinOp::Add, left, right) = &expr.kind {
            if let Some(offset) = self.constant(right, Type::Int) {
                if let Ok(offset) = i16::try_from(offset) {
                    let base = match self.simple(left, Type::Int) {
                        Some(A(n)) => n,
                        _ => {
                            self.value(left, Type::Int)?;
                            self.asm.mov(L, D(0), A(0));
                            0
                        }
                    };
                    return Ok(Off(offset, base));
                }
            }
        }
        match self.simple(expr, Type::Int) {
            Some(A(n)) => Ok(At(n)),
            Some(ea) => {
                self.asm.mov(L, ea, A(0));
                Ok(At(0))
            }
            None => {
                self.value(expr, Type::Int)?;
                self.asm.mov(L, D(0), A(0));
                Ok(At(0))
            }
        }
    }

    /// Functions for more than one type
    fn special(&mut self, expr: &Expr, name: &str, args: &[Expr]) -> Result<bool, CompileError> {
        let own = self.types.expr(expr);
        match name {
            "flr" | "ceil" => {
                let from = self.types.expr(&args[0]);
                self.value(&args[0], from)?;
                if name == "ceil" && from == Type::Fixed {
                    self.asm.op(Op::Add, L, Imm(0xFFFF), D(0));
                }
                self.convert(from, Type::Int, false);
            }
            "abs" => {
                self.value(&args[0], own)?;
                let done = self.asm.label();
                self.asm.tst(L, D(0));
                self.asm.branch(Cond::Pl, done);
                self.asm.neg(L, D(0));
                self.asm.bind(done);
            }
            "sgn" => {
                let from = self.types.expr(&args[0]);
                self.value(&args[0], from)?;
                let done = self.asm.label();
                self.asm.tst(L, D(0));
                self.asm.branch(Cond::Eq, done);
                self.asm.mov(L, Imm(1), D(1));
                self.asm.tst(L, D(0));
                self.asm.branch(Cond::Pl, done);
                self.asm.mov(L, Imm(-1), D(1));
                self.asm.bind(done);
                // For 0, `D1` is whatever it was.
                let zero = self.asm.label();
                self.asm.tst(L, D(0));
                self.asm.branch(Cond::Eq, zero);
                self.asm.mov(L, D(1), D(0));
                self.asm.bind(zero);
            }
            "min" | "max" => {
                self.value(&args[0], own)?;
                for arg in &args[1..] {
                    self.keep(arg, own, if name == "min" { Cond::Le } else { Cond::Ge })?;
                }
            }
            "mid" => {
                // The one in the middle: max(min(a, b), min(max(a, b), c))
                for arg in args.iter().rev() {
                    self.push(arg, own)?;
                }
                self.call_library("__mid");
                self.asm.lea(Off(12, SP), SP);
            }
            "str" => {
                self.push_text(&args[0])?;
                self.asm.mov(L, POP, D(0));
            }
            "add" => {
                let element = self.element_type(&args[0]);
                match args.get(2) {
                    Some(at) => self.push(at, Type::Int)?,
                    None => self.asm.mov(L, Imm(NONE), PUSH),
                }
                self.push(&args[1], element)?;
                let list = self.types.expr(&args[0]);
                self.push(&args[0], list)?;
                self.call_library("__add");
                self.asm.lea(Off(12, SP), SP);
            }
            "remove" => {
                let element = self.element_type(&args[0]);
                self.asm.mov(L, Imm(element.nil()), PUSH);
                match args.get(1) {
                    Some(at) => self.push(at, Type::Int)?,
                    None => self.asm.mov(L, Imm(NONE), PUSH),
                }
                let list = self.types.expr(&args[0]);
                self.push(&args[0], list)?;
                self.call_library("__remove");
                self.asm.lea(Off(12, SP), SP);
            }
            "sort" => {
                let list = self.types.expr(&args[0]);
                self.push(&args[0], list)?;
                self.call_library("__sort");
                self.asm.op(Op::Add, L, Imm(4), A(SP));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn element_type(&self, list: &Expr) -> Type {
        match self.types.expr(list) {
            Type::List(element) => self.types.element(element),
            _ => Type::Int,
        }
    }

    /// Take the value in place of `D0`, unless `D0` is already like the condition says.
    fn keep(&mut self, arg: &Expr, own: Type, cond: Cond) -> Done {
        let ea = if self.is_near(arg, own) {
            self.near(arg, own).expect("it was near")
        } else {
            self.asm.mov(L, D(0), PUSH);
            self.value(arg, own)?;
            self.asm.mov(L, D(0), D(1));
            self.asm.mov(L, POP, D(0));
            D(1)
        };
        let done = self.asm.label();
        self.asm.op(Op::Cmp, L, ea, D(0));
        self.asm.branch(cond, done);
        self.asm.mov(L, ea, D(0));
        self.asm.bind(done);
        Ok(())
    }

    // --- Statements ---

    fn block(&mut self, block: &Block) -> Done {
        block.iter().try_for_each(|stmt| self.statement(stmt))
    }

    fn mark_line(&mut self, line: u32) {
        if self.lines.last().is_none_or(|(_, last)| *last != line) {
            self.lines.push((self.asm.here(), line));
        }
    }

    fn statement(&mut self, stmt: &Stmt) -> Done {
        self.mark_line(stmt.line);
        match &stmt.kind {
            StmtKind::Assign(targets, values) => {
                if let ([target], [value]) = (&targets[..], &values[..]) {
                    return self.assign(target, value);
                }
                let own: Vec<Type> = targets.iter().map(|t| self.types.expr(t)).collect();
                let pairs = || targets.iter().zip(values).zip(&own);
                if pairs().all(|((_, value), own)| self.constant(value, *own).is_some()) {
                    return pairs().try_for_each(|((target, value), _)| self.assign(target, value));
                }
                for (value, own) in values.iter().zip(&own) {
                    self.push(value, *own)?;
                }
                for target in targets.iter().rev() {
                    self.asm.mov(L, POP, D(0));
                    self.store(target)?;
                }
                Ok(())
            }
            StmtKind::OpAssign(target, op, value) => self.change(stmt.line, target, *op, value),
            StmtKind::Expr(expr) => self.raw(expr),
            StmtKind::If(arms, other) => {
                let done = self.asm.label();
                for (i, (cond, body)) in arms.iter().enumerate() {
                    let next = self.asm.label();
                    self.mark_line(cond.line);
                    self.jump_if(cond, false, next)?;
                    self.block(body)?;
                    if i + 1 < arms.len() || other.is_some() {
                        self.asm.branch(Cond::Always, done);
                    }
                    self.asm.bind(next);
                }
                if let Some(body) = other {
                    self.block(body)?;
                }
                self.asm.bind(done);
                Ok(())
            }
            StmtKind::While(cond, body) => {
                let (test, end) = (self.asm.label(), self.asm.label());
                let start = self.asm.label();
                self.asm.branch(Cond::Always, test);
                self.asm.bind(start);
                self.loop_body(body, end)?;
                self.asm.bind(test);
                self.mark_line(stmt.line);
                self.jump_if(cond, true, start)?;
                self.asm.bind(end);
                Ok(())
            }
            StmtKind::Repeat(body, cond) => {
                let (start, end) = (self.asm.mark(), self.asm.label());
                self.loop_body(body, end)?;
                self.mark_line(cond.line);
                self.jump_if(cond, false, start)?;
                self.asm.bind(end);
                Ok(())
            }
            StmtKind::For {
                var,
                limit,
                start,
                end,
                step,
                body,
            } => {
                let own = self.types.local(self.function, *var);
                let limit_type = self.types.local(self.function, *limit);
                let (var, place) = (self.places[*var], self.places[*limit]);
                self.value(start, own)?;
                self.asm.mov(L, D(0), PUSH);
                self.value(end, limit_type)?;
                self.asm.mov(L, D(0), place);
                self.asm.mov(L, POP, var);
                let step = self.constant(step, own).unwrap_or(1);
                let (test, done) = (self.asm.label(), self.asm.label());
                let again = self.asm.label();
                self.asm.branch(Cond::Always, test);
                self.asm.bind(again);
                self.loop_body(body, done)?;
                self.mark_line(stmt.line);
                self.add_number(step, var);
                self.asm.bind(test);
                self.asm.mov(L, var, D(0));
                if own != limit_type {
                    self.convert(own, limit_type, false);
                }
                self.asm.op(Op::Cmp, L, place, D(0));
                let cond = if step > 0 { Cond::Le } else { Cond::Ge };
                self.asm.branch(cond, again);
                self.asm.bind(done);
                Ok(())
            }
            StmtKind::Each {
                index,
                value,
                list,
                source,
                body,
            } => {
                let own = self.types.local(self.function, *list);
                let element = match own {
                    Type::List(element) => self.types.element(element),
                    _ => Type::Int,
                };
                let to = self.types.local(self.function, *value);
                let [index, value, list] = [*index, *value, *list].map(|n| self.places[n]);
                self.value(source, own)?;
                self.asm.mov(L, D(0), list);
                self.asm.mov(L, Imm(0), D(0));
                self.asm.mov(L, D(0), index);
                let (test, done) = (self.asm.label(), self.asm.label());
                let again = self.asm.label();
                self.asm.branch(Cond::Always, test);
                self.asm.bind(again);
                self.asm.mov(L, Off(8, 0), A(0));
                self.asm.shift(Shift::Lsl, L, Imm(2), 0);
                self.asm.mov(L, Index(0, 0, 0), D(0));
                self.convert(element, to, true);
                self.asm.mov(L, D(0), value);
                self.add_number(1, index);
                self.loop_body(body, done)?;
                self.mark_line(stmt.line);
                self.asm.bind(test);
                self.asm.mov(L, list, A(0));
                self.asm.mov(L, index, D(0));
                self.asm.op(Op::Cmp, L, At(0), D(0));
                self.asm.branch(Cond::Cs, again);
                self.asm.bind(done);
                Ok(())
            }
            StmtKind::Return(value) => {
                if let Some(value) = value {
                    let own = self.types.result(self.function);
                    self.value(value, own)?;
                }
                let exit = self.exit;
                self.asm.branch(Cond::Always, exit);
                Ok(())
            }
            StmtKind::Break => {
                let end = *self.breaks.last().expect("the parser checked it");
                self.asm.branch(Cond::Always, end);
                Ok(())
            }
        }
    }

    fn loop_body(&mut self, body: &Block, end: Label) -> Done {
        self.breaks.push(end);
        let result = self.block(body);
        self.breaks.pop();
        result
    }

    fn add_number(&mut self, val: i32, to: Ea) {
        self.asm.op(Op::Add, L, Imm(val), to);
    }

    fn assign(&mut self, target: &Expr, value: &Expr) -> Done {
        let own = self.types.expr(target);
        if let ExprKind::Var(var) = target.kind {
            if let Var::Global(n) = var {
                if self.constants[n].is_some() {
                    return Ok(());
                }
            }
            let place = self.place(var);
            if let Some(ea) = self.near(value, own) {
                self.asm.mov(L, ea, place);
                return Ok(());
            }
            self.value(value, own)?;
            self.asm.mov(L, D(0), place);
            return Ok(());
        }
        self.value(value, own)?;
        self.store(target)
    }

    fn place(&self, var: Var) -> Ea {
        match var {
            Var::Local(n) => self.places[n],
            Var::Global(n) => Abs(self.global_address(n)),
        }
    }

    /// Give `D0` to a variable or a part of a table.
    fn store(&mut self, target: &Expr) -> Done {
        match &target.kind {
            ExprKind::Var(var) => {
                let place = self.place(*var);
                self.asm.mov(L, D(0), place);
            }
            ExprKind::Field(object, _) => {
                let own = self.types.expr(target);
                if !self.is_near(target, own) {
                    self.asm.mov(L, D(0), PUSH);
                    let object_type = self.types.expr(object);
                    self.expect_table(object)?;
                    self.value(object, object_type)?;
                    self.asm.mov(L, D(0), A(0));
                    let offset = self.field_offset(target);
                    self.asm.mov(L, POP, Off(offset, 0));
                } else if let Some(ea) = self.near(target, own) {
                    self.asm.mov(L, D(0), ea);
                }
            }
            ExprKind::Index(object, key) => {
                self.asm.mov(L, D(0), PUSH);
                self.list_and_index(object, key)?;
                self.asm.mov(L, POP, D(1));
                self.call_library("__set");
            }
            _ => {}
        }
        Ok(())
    }

    fn field_offset(&self, field: &Expr) -> i16 {
        let ExprKind::Field(object, name) = &field.kind else {
            return 0;
        };
        match self.types.expr(object) {
            Type::Record(record) => self.types.field(record, name).0,
            _ => 0,
        }
    }

    /// `target op= value`
    fn change(&mut self, line: u32, target: &Expr, op: BinOp, value: &Expr) -> Done {
        let own = self.types.expr(target);
        let mut has_call = false;
        if let ExprKind::Field(object, _) | ExprKind::Index(object, _) = &target.kind {
            each_part(object, &mut |part| {
                has_call |= matches!(part.kind, ExprKind::Call(..) | ExprKind::Table(_));
            });
        }
        if has_call {
            return Err(CompileError {
                line,
                message: "put what the function gives in a variable first".into(),
            });
        }
        if matches!(op, BinOp::Add | BinOp::Sub) && self.is_near(target, own) {
            let op = if op == BinOp::Add { Op::Add } else { Op::Sub };
            // A number, or what is in a data register, can be added anywhere.
            let from = match self.simple(value, own) {
                Some(ea @ (Imm(_) | D(_))) => ea,
                _ => {
                    self.value(value, own)?;
                    D(0)
                }
            };
            let to = self.near(target, own).expect("it was near");
            self.asm.op(op, L, from, to);
            return Ok(());
        }
        let expr = Expr {
            id: target.id,
            line,
            kind: ExprKind::Bin(op, Box::new(target.clone()), Box::new(value.clone())),
        };
        let result = match op {
            BinOp::Div => Type::Fixed,
            BinOp::Concat => Type::Str,
            _ => own,
        };
        self.binary(&expr, op, target, value)?;
        self.convert(result, own, false);
        self.store(target)
    }
}

fn n_is_positive(n: Option<i32>) -> bool {
    n.is_some_and(|n| n >= 0)
}

/// A value of one type is the same as the other.
fn needs_nothing(from: Type, to: Type) -> bool {
    let is_fixed = |own| own == Type::Fixed;
    from == to || !(is_fixed(from) && to == Type::Int || from == Type::Int && is_fixed(to))
}

// --- Looking through the program ---

/// Every statement, with the number of loops around it
fn each_statement<'b>(block: &'b Block, see: &mut dyn FnMut(&'b Stmt, u32)) {
    fn walk<'b>(block: &'b Block, depth: u32, see: &mut dyn FnMut(&'b Stmt, u32)) {
        for stmt in block {
            see(stmt, depth);
            match &stmt.kind {
                StmtKind::If(arms, other) => {
                    arms.iter().for_each(|(_, body)| walk(body, depth, see));
                    if let Some(body) = other {
                        walk(body, depth, see);
                    }
                }
                StmtKind::While(_, body)
                | StmtKind::Repeat(body, _)
                | StmtKind::For { body, .. }
                | StmtKind::Each { body, .. } => walk(body, depth + 1, see),
                _ => {}
            }
        }
    }
    walk(block, 0, see);
}

/// The expressions of a statement, without those in its blocks
fn expressions(stmt: &Stmt) -> Vec<&Expr> {
    match &stmt.kind {
        StmtKind::Assign(targets, values) => targets.iter().chain(values).collect(),
        StmtKind::OpAssign(target, _, value) => vec![target, value],
        StmtKind::Expr(expr) => vec![expr],
        StmtKind::If(arms, _) => arms.iter().map(|(cond, _)| cond).collect(),
        StmtKind::While(cond, _) | StmtKind::Repeat(_, cond) => vec![cond],
        StmtKind::For {
            start, end, step, ..
        } => vec![start, end, step],
        StmtKind::Each { source, .. } => vec![source],
        StmtKind::Return(value) => value.iter().collect(),
        StmtKind::Break => Vec::new(),
    }
}

/// An expression and everything in it
fn each_part<'b>(expr: &'b Expr, see: &mut dyn FnMut(&'b Expr)) {
    see(expr);
    match &expr.kind {
        ExprKind::Field(value, _)
        | ExprKind::Not(value)
        | ExprKind::Neg(value)
        | ExprKind::Len(value) => each_part(value, see),
        ExprKind::Index(a, b)
        | ExprKind::Bin(_, a, b)
        | ExprKind::And(a, b)
        | ExprKind::Or(a, b) => {
            each_part(a, see);
            each_part(b, see);
        }
        ExprKind::Call(_, args) => args.iter().for_each(|arg| each_part(arg, see)),
        ExprKind::Table(fields) => fields.iter().for_each(|(_, value)| each_part(value, see)),
        _ => {}
    }
}

fn each_call<'b>(block: &'b Block, see: &mut dyn FnMut(&'b str)) {
    each_statement(block, &mut |stmt, _| {
        for expr in expressions(stmt) {
            each_part(expr, &mut |part| {
                if let ExprKind::Call(name, _) = &part.kind {
                    see(name);
                }
            });
        }
    });
}

fn count_uses(block: &Block, uses: &mut [Use]) {
    let weight = |depth: u32| 8u64.pow(depth.min(6));
    each_statement(block, &mut |stmt, depth| {
        for expr in expressions(stmt) {
            let is_condition = matches!(stmt.kind, StmtKind::While(..) | StmtKind::Repeat(..));
            let weight = weight(depth + is_condition as u32);
            each_part(expr, &mut |part| {
                let base = match &part.kind {
                    ExprKind::Var(Var::Local(n)) => {
                        uses[*n].count += weight;
                        None
                    }
                    ExprKind::Field(object, _) | ExprKind::Index(object, _) => Some(&**object),
                    ExprKind::Call(name, args) if is_memory(name) => {
                        args.first().map(|address| match &address.kind {
                            ExprKind::Bin(BinOp::Add, left, _) => &**left,
                            _ => address,
                        })
                    }
                    _ => None,
                };
                if let Some(ExprKind::Var(Var::Local(n))) = base.map(|base| &base.kind) {
                    uses[*n].as_base += weight;
                }
            });
        }
        let inner = weight(depth + 1);
        match &stmt.kind {
            StmtKind::For { var, limit, .. } => {
                uses[*var].count += inner * 2;
                uses[*limit].count += inner;
            }
            StmtKind::Each {
                index, value, list, ..
            } => {
                uses[*index].count += inner * 2;
                uses[*value].count += inner;
                uses[*list].count += inner;
                uses[*list].as_base += inner;
            }
            _ => {}
        }
    });
}

fn is_memory(name: &str) -> bool {
    name.starts_with("peek") || name.starts_with("poke")
}
