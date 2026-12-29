//! Turns tokens into a program, resolving every name on the way.

use super::ast::*;
use super::lexer::{Tok, Token};
use super::CompileError;
use std::rc::Rc;

/// Expressions and blocks within each other, and operators in a row
const MAX_DEPTH: usize = 100;

/// Variables that can be seen, in blocks within each other
type Scopes = Vec<Vec<(Rc<str>, Var)>>;

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    program: Program,
    /// Names of the top level
    top: Vec<(Rc<str>, Var)>,
    scopes: Scopes,
    locals: Vec<Rc<str>>,
    loops: usize,
}

/// Parse a whole program.
pub fn parse(tokens: Vec<Token>) -> Result<Program, CompileError> {
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
        program: Program::default(),
        top: Vec::new(),
        scopes: Vec::new(),
        locals: Vec::new(),
        loops: 0,
    };
    // The place of the code outside of the functions
    p.program.functions.push(Function {
        name: "".into(),
        line: 0,
        params: 0,
        locals: Vec::new(),
        body: Vec::new(),
    });
    let body = p.block()?;
    if p.peek() != &Tok::Eof {
        return Err(p.error(format!("did not expect {}", describe(p.peek()))));
    }
    p.program.functions[0].body = body;
    p.program.functions[0].locals = p.locals;
    Ok(p.program)
}

fn describe(tok: &Tok) -> String {
    match tok {
        Tok::Int(n) => format!("the number {n}"),
        Tok::Fixed(n) => format!("the number {}", *n as f64 / 65536.0),
        Tok::Str(s) => format!("the text \"{s}\""),
        Tok::Name(n) => format!("`{n}`"),
        Tok::Eof => "the end of the program".to_string(),
        other => format!("`{}`", symbol(other)),
    }
}

fn symbol(tok: &Tok) -> &'static str {
    match tok {
        Tok::And => "and",
        Tok::Break => "break",
        Tok::Do => "do",
        Tok::Else => "else",
        Tok::Elseif => "elseif",
        Tok::End => "end",
        Tok::False => "false",
        Tok::For => "for",
        Tok::Function => "function",
        Tok::If => "if",
        Tok::In => "in",
        Tok::Local => "local",
        Tok::Nil => "nil",
        Tok::Not => "not",
        Tok::Or => "or",
        Tok::Repeat => "repeat",
        Tok::Return => "return",
        Tok::Then => "then",
        Tok::True => "true",
        Tok::Until => "until",
        Tok::While => "while",
        Tok::Plus => "+",
        Tok::Minus => "-",
        Tok::Star => "*",
        Tok::Slash => "/",
        Tok::SlashSlash => "//",
        Tok::Percent => "%",
        Tok::Caret => "^",
        Tok::Hash => "#",
        Tok::Eq => "==",
        Tok::Ne => "~=",
        Tok::Lt => "<",
        Tok::Le => "<=",
        Tok::Gt => ">",
        Tok::Ge => ">=",
        Tok::Assign => "=",
        Tok::PlusAssign => "+=",
        Tok::MinusAssign => "-=",
        Tok::StarAssign => "*=",
        Tok::SlashAssign => "/=",
        Tok::PercentAssign => "%=",
        Tok::Concat => "..",
        Tok::ConcatAssign => "..=",
        Tok::LParen => "(",
        Tok::RParen => ")",
        Tok::LBrace => "{",
        Tok::RBrace => "}",
        Tok::LBracket => "[",
        Tok::RBracket => "]",
        Tok::Semi => ";",
        Tok::Colon => ":",
        Tok::Comma => ",",
        Tok::Dot => ".",
        Tok::Int(_) | Tok::Fixed(_) | Tok::Str(_) | Tok::Name(_) | Tok::Eof => "?",
    }
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.tokens[self.pos].tok
    }

    fn peek_at(&self, n: usize) -> &Tok {
        &self.tokens[(self.pos + n).min(self.tokens.len() - 1)].tok
    }

    fn line(&self) -> u32 {
        self.tokens[self.pos].line
    }

    fn next(&mut self) -> Tok {
        let tok = self.tokens[self.pos].tok.clone();
        if self.pos < self.tokens.len() - 1 {
            self.pos += 1;
        }
        tok
    }

    fn error(&self, message: String) -> CompileError {
        CompileError {
            line: self.line(),
            message,
        }
    }

    fn accept(&mut self, tok: &Tok) -> bool {
        if self.peek() == tok {
            self.next();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, tok: Tok, context: &str) -> Result<(), CompileError> {
        if self.accept(&tok) {
            Ok(())
        } else {
            Err(self.error(format!(
                "expected `{}` {context}, found {}",
                symbol(&tok),
                describe(self.peek())
            )))
        }
    }

    fn name(&mut self, context: &str) -> Result<Rc<str>, CompileError> {
        match self.next() {
            Tok::Name(n) => Ok(n),
            other => {
                self.pos -= 1;
                Err(self.error(format!(
                    "expected a name {context}, found {}",
                    describe(&other)
                )))
            }
        }
    }

    fn make(&mut self, line: u32, kind: ExprKind) -> Expr {
        let id = self.program.exprs;
        self.program.exprs += 1;
        Expr { id, line, kind }
    }

    // ---- Names ----

    /// Make a variable that is seen from here on.
    fn declare(&mut self, name: Rc<str>) -> Var {
        if let Some(scope) = self.scopes.last_mut() {
            let var = Var::Local(self.locals.len());
            self.locals.push(name.clone());
            scope.push((name, var));
            return var;
        }
        let var = self.new_global(name.clone());
        self.top.push((name, var));
        var
    }

    fn declare_local(&mut self, name: &str) -> usize {
        match self.declare(name.into()) {
            Var::Local(n) | Var::Global(n) => n,
        }
    }

    fn new_global(&mut self, name: Rc<str>) -> Var {
        self.program.globals.push(name);
        Var::Global(self.program.globals.len() - 1)
    }

    fn resolve(&mut self, name: &Rc<str>) -> Var {
        let locals = self
            .scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev());
        let mut all = locals.chain(self.top.iter().rev());
        if let Some((_, var)) = all.find(|(n, _)| n == name) {
            return *var;
        }
        let var = self.new_global(name.clone());
        // It is behind all names that are declared.
        self.top.insert(0, (name.clone(), var));
        var
    }

    fn var(&mut self, line: u32, var: Var) -> Expr {
        self.make(line, ExprKind::Var(var))
    }

    // ---- Statements ----

    fn block_end(&self) -> bool {
        matches!(
            self.peek(),
            Tok::End | Tok::Else | Tok::Elseif | Tok::Until | Tok::Eof
        )
    }

    /// Parse something that can hold more of its kind
    fn nested<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T, CompileError>,
    ) -> Result<T, CompileError> {
        self.check(self.depth)?;
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn check(&self, depth: usize) -> Result<(), CompileError> {
        if depth >= MAX_DEPTH {
            return Err(self.error("this is too long or too deep: split it up".into()));
        }
        Ok(())
    }

    fn block(&mut self) -> Result<Block, CompileError> {
        self.nested(Self::statements)
    }

    fn statements(&mut self) -> Result<Block, CompileError> {
        let mut stmts = Vec::new();
        while !self.block_end() {
            if self.accept(&Tok::Semi) {
                continue;
            }
            let is_return = self.peek() == &Tok::Return;
            if let Some(kind) = self.function()? {
                stmts.extend(kind);
                continue;
            }
            stmts.push(self.statement()?);
            if is_return {
                self.accept(&Tok::Semi);
                if !self.block_end() {
                    return Err(self.error("`return` must be the last thing in its block".into()));
                }
            }
        }
        Ok(stmts)
    }

    fn scoped_block(&mut self) -> Result<Block, CompileError> {
        self.scopes.push(Vec::new());
        let block = self.block();
        self.scopes.pop();
        block
    }

    fn loop_body(&mut self) -> Result<Block, CompileError> {
        self.loops += 1;
        let body = self.scoped_block();
        self.loops -= 1;
        body
    }

    /// `function name()` and `local function name()`, if there is one here
    fn function(&mut self) -> Result<Option<Block>, CompileError> {
        let is_local = self.peek() == &Tok::Local && self.peek_at(1) == &Tok::Function;
        if !is_local && self.peek() != &Tok::Function {
            return Ok(None);
        }
        let line = self.line();
        if is_local {
            self.next();
        }
        self.next();
        if !self.scopes.is_empty() {
            return Err(self.error("a function cannot be inside of another block".into()));
        }
        let name = self.name("after `function`")?;
        if matches!(self.peek(), Tok::Dot | Tok::Colon) {
            return Err(self.error("a function cannot be part of a table".into()));
        }
        if self.program.functions.iter().any(|f| f.name == name) {
            return Err(self.error(format!("there are two functions `{name}`")));
        }
        self.expect(Tok::LParen, "before the parameters")?;
        let outer = std::mem::take(&mut self.locals);
        self.scopes.push(Vec::new());
        let mut params = 0;
        while !self.accept(&Tok::RParen) {
            if params > 0 {
                self.expect(Tok::Comma, "between parameters")?;
            }
            let param = self.name("as a parameter")?;
            self.declare(param);
            params += 1;
        }
        let body = self.block()?;
        self.expect(Tok::End, "to close `function`")?;
        self.scopes.pop();
        let locals = std::mem::replace(&mut self.locals, outer);
        self.program.functions.push(Function {
            name,
            line,
            params,
            locals,
            body,
        });
        Ok(Some(Vec::new()))
    }

    fn statement(&mut self) -> Result<Stmt, CompileError> {
        let line = self.line();
        let kind = match self.peek().clone() {
            Tok::Local => self.local(line)?,
            Tok::If => {
                self.next();
                let mut arms = Vec::new();
                let mut other = None;
                loop {
                    let cond = self.expr()?;
                    self.expect(Tok::Then, "after the condition")?;
                    arms.push((cond, self.scoped_block()?));
                    if self.accept(&Tok::Elseif) {
                        continue;
                    }
                    if self.accept(&Tok::Else) {
                        other = Some(self.scoped_block()?);
                    }
                    break;
                }
                self.expect(Tok::End, "to close `if`")?;
                StmtKind::If(arms, other)
            }
            Tok::While => {
                self.next();
                let cond = self.expr()?;
                self.expect(Tok::Do, "after the condition of `while`")?;
                let body = self.loop_body()?;
                self.expect(Tok::End, "to close `while`")?;
                StmtKind::While(cond, body)
            }
            Tok::Repeat => {
                self.next();
                self.loops += 1;
                self.scopes.push(Vec::new());
                let body = self.block()?;
                self.loops -= 1;
                self.expect(Tok::Until, "to close `repeat`")?;
                let cond = self.expr()?;
                self.scopes.pop();
                StmtKind::Repeat(body, cond)
            }
            Tok::For => self.for_loop(line)?,
            Tok::Do => {
                self.next();
                let body = self.scoped_block()?;
                self.expect(Tok::End, "to close `do`")?;
                let always = self.make(line, ExprKind::Bool(true));
                StmtKind::If(vec![(always, body)], None)
            }
            Tok::Return => {
                self.next();
                let has_value = !self.block_end() && self.peek() != &Tok::Semi;
                let value = has_value.then(|| self.expr()).transpose()?;
                if self.peek() == &Tok::Comma {
                    return Err(self.error("a function can only return one value".into()));
                }
                StmtKind::Return(value)
            }
            Tok::Break => {
                if self.loops == 0 {
                    return Err(self.error("`break` is only for loops".into()));
                }
                self.next();
                StmtKind::Break
            }
            _ => self.expr_statement()?,
        };
        Ok(Stmt { kind, line })
    }

    fn local(&mut self, line: u32) -> Result<StmtKind, CompileError> {
        self.next();
        let mut names = vec![self.name("after `local`")?];
        while self.accept(&Tok::Comma) {
            names.push(self.name("after `,`")?);
        }
        let mut values = Vec::new();
        if self.accept(&Tok::Assign) {
            values = self.expr_list()?;
        }
        // The new names are seen only after their values.
        let mut targets = Vec::new();
        for name in names {
            let var = self.declare(name);
            targets.push(self.var(line, var));
        }
        self.assignment(line, targets, values)
    }

    /// Variables without a value become `nil`.
    fn assignment(
        &mut self,
        line: u32,
        targets: Vec<Expr>,
        mut values: Vec<Expr>,
    ) -> Result<StmtKind, CompileError> {
        if values.len() > targets.len() {
            return Err(self.error("there are more values than variables".into()));
        }
        while values.len() < targets.len() {
            values.push(self.make(line, ExprKind::Nil));
        }
        Ok(StmtKind::Assign(targets, values))
    }

    fn for_loop(&mut self, line: u32) -> Result<StmtKind, CompileError> {
        self.next();
        let first = self.name("after `for`")?;
        if self.accept(&Tok::Assign) {
            let start = self.expr()?;
            self.expect(Tok::Comma, "after the start of `for`")?;
            let end = self.expr()?;
            let step = if self.accept(&Tok::Comma) {
                self.expr()?
            } else {
                self.make(line, ExprKind::Int(1))
            };
            self.expect(Tok::Do, "in `for`")?;
            self.scopes.push(Vec::new());
            let var = self.declare_local(&first);
            let limit = self.declare_local("(end)");
            let body = self.loop_body();
            self.scopes.pop();
            self.expect(Tok::End, "to close `for`")?;
            return Ok(StmtKind::For {
                var,
                limit,
                start,
                end,
                step,
                body: body?,
            });
        }
        let help = "write `for i, value in ipairs(list) do`";
        if !self.accept(&Tok::Comma) {
            return Err(self.error(help.into()));
        }
        let second = self.name("after `,` in `for`")?;
        self.expect(Tok::In, "in `for`")?;
        if self.peek() != &Tok::Name("ipairs".into()) {
            return Err(self.error(help.into()));
        }
        self.next();
        self.expect(Tok::LParen, "after `ipairs`")?;
        let source = self.expr()?;
        self.expect(Tok::RParen, "after the list")?;
        self.expect(Tok::Do, "in `for`")?;
        self.scopes.push(Vec::new());
        let index = self.declare_local(&first);
        let value = self.declare_local(&second);
        let list = self.declare_local("(list)");
        let body = self.loop_body();
        self.scopes.pop();
        self.expect(Tok::End, "to close `for`")?;
        Ok(StmtKind::Each {
            index,
            value,
            list,
            source,
            body: body?,
        })
    }

    fn expr_statement(&mut self) -> Result<StmtKind, CompileError> {
        let line = self.line();
        let first = self.suffixed()?;
        let op = match self.peek() {
            Tok::PlusAssign => Some(BinOp::Add),
            Tok::MinusAssign => Some(BinOp::Sub),
            Tok::StarAssign => Some(BinOp::Mul),
            Tok::SlashAssign => Some(BinOp::Div),
            Tok::PercentAssign => Some(BinOp::Mod),
            Tok::ConcatAssign => Some(BinOp::Concat),
            _ => None,
        };
        let not_assignable = "only a variable or a part of a table can be changed";
        if let Some(op) = op {
            self.next();
            if !assignable(&first) {
                return Err(self.error(not_assignable.into()));
            }
            return Ok(StmtKind::OpAssign(first, op, self.expr()?));
        }
        if matches!(self.peek(), Tok::Assign | Tok::Comma) {
            let mut targets = vec![first];
            while self.accept(&Tok::Comma) {
                targets.push(self.suffixed()?);
            }
            self.expect(Tok::Assign, "in the assignment")?;
            if !targets.iter().all(assignable) {
                return Err(self.error(not_assignable.into()));
            }
            let values = self.expr_list()?;
            return self.assignment(line, targets, values);
        }
        match first.kind {
            ExprKind::Call(..) => Ok(StmtKind::Expr(first)),
            _ => Err(self.error(format!(
                "this does nothing: a line should set something or call a function{}",
                match self.peek() {
                    Tok::Eof => String::new(),
                    other => format!(" (found {} after it)", describe(other)),
                }
            ))),
        }
    }

    fn expr_list(&mut self) -> Result<Vec<Expr>, CompileError> {
        let mut list = vec![self.expr()?];
        while self.accept(&Tok::Comma) {
            list.push(self.expr()?);
        }
        Ok(list)
    }

    // ---- Expressions ----

    pub fn expr(&mut self) -> Result<Expr, CompileError> {
        self.binary(0)
    }

    fn binary(&mut self, min_prec: u8) -> Result<Expr, CompileError> {
        let mut left = self.nested(Self::unary)?;
        for count in 0.. {
            let (prec, right_assoc) = match self.peek() {
                Tok::Or => (1, false),
                Tok::And => (2, false),
                Tok::Eq | Tok::Ne | Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge => (3, false),
                Tok::Concat => (4, true),
                Tok::Plus | Tok::Minus => (5, false),
                Tok::Star | Tok::Slash | Tok::SlashSlash | Tok::Percent => (6, false),
                Tok::Caret => (8, true),
                _ => break,
            };
            if prec < min_prec {
                break;
            }
            self.check(count)?;
            let line = self.line();
            let op = self.next();
            let next_min = if right_assoc { prec } else { prec + 1 };
            let right = if op == Tok::Caret {
                // -x^2 is -(x^2), but 2^-1 works
                self.nested(Self::power_operand)?
            } else {
                self.nested(|p| p.binary(next_min))?
            };
            let (l, r) = (Box::new(left), Box::new(right));
            let op = match op {
                Tok::Eq => BinOp::Eq,
                Tok::Ne => BinOp::Ne,
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                Tok::Concat => BinOp::Concat,
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::SlashSlash => BinOp::IntDiv,
                Tok::Percent => BinOp::Mod,
                Tok::Caret => BinOp::Pow,
                op => {
                    let kind = if op == Tok::Or {
                        ExprKind::Or(l, r)
                    } else {
                        ExprKind::And(l, r)
                    };
                    left = self.make(line, kind);
                    continue;
                }
            };
            left = self.make(line, ExprKind::Bin(op, l, r));
        }
        Ok(left)
    }

    fn power_operand(&mut self) -> Result<Expr, CompileError> {
        let line = self.line();
        if self.accept(&Tok::Minus) {
            let operand = self.nested(Self::power_operand)?;
            return Ok(self.negative(line, operand));
        }
        self.power()
    }

    fn power(&mut self) -> Result<Expr, CompileError> {
        let line = self.line();
        let base = self.suffixed()?;
        if self.accept(&Tok::Caret) {
            let exp = self.nested(Self::power_operand)?;
            let kind = ExprKind::Bin(BinOp::Pow, Box::new(base), Box::new(exp));
            return Ok(self.make(line, kind));
        }
        Ok(base)
    }

    fn negative(&mut self, line: u32, operand: Expr) -> Expr {
        let kind = match operand.kind {
            ExprKind::Int(n) => ExprKind::Int(n.wrapping_neg()),
            ExprKind::Fixed(n) => ExprKind::Fixed(n.wrapping_neg()),
            _ => ExprKind::Neg(Box::new(operand)),
        };
        self.make(line, kind)
    }

    fn unary(&mut self) -> Result<Expr, CompileError> {
        let line = self.line();
        let op = self.peek().clone();
        if !matches!(op, Tok::Not | Tok::Minus | Tok::Hash) {
            return self.power();
        }
        self.next();
        // These bind tighter than everything but `^`.
        let operand = self.nested(Self::unary)?;
        Ok(match op {
            Tok::Minus => self.negative(line, operand),
            Tok::Not => self.make(line, ExprKind::Not(Box::new(operand))),
            _ => self.make(line, ExprKind::Len(Box::new(operand))),
        })
    }

    fn primary(&mut self) -> Result<Expr, CompileError> {
        let line = self.line();
        let kind = match self.next() {
            Tok::Nil => ExprKind::Nil,
            Tok::True => ExprKind::Bool(true),
            Tok::False => ExprKind::Bool(false),
            Tok::Int(n) => ExprKind::Int(n),
            Tok::Fixed(n) => ExprKind::Fixed(n),
            Tok::Str(s) => ExprKind::Str(s),
            Tok::Name(name) => match self.peek() {
                Tok::LParen | Tok::Str(_) | Tok::LBrace => {
                    let args = self.call_args()?;
                    ExprKind::Call(name, args)
                }
                _ => ExprKind::Var(self.resolve(&name)),
            },
            Tok::LParen => {
                let e = self.expr()?;
                self.expect(Tok::RParen, "to close `(`")?;
                return Ok(e);
            }
            Tok::LBrace => ExprKind::Table(self.table()?),
            Tok::Function => {
                self.pos -= 1;
                let message = "a function needs a name, and cannot be kept in a variable";
                return Err(self.error(message.into()));
            }
            other => {
                self.pos -= 1;
                return Err(self.error(format!("expected a value, found {}", describe(&other))));
            }
        };
        Ok(self.make(line, kind))
    }

    fn suffixed(&mut self) -> Result<Expr, CompileError> {
        let mut e = self.primary()?;
        for count in 0.. {
            self.check(count)?;
            let line = self.line();
            let kind = match self.peek() {
                Tok::Dot => {
                    self.next();
                    let key = self.name("after `.`")?;
                    ExprKind::Field(Box::new(e), key)
                }
                Tok::LBracket => {
                    self.next();
                    let key = self.expr()?;
                    self.expect(Tok::RBracket, "to close `[`")?;
                    match key.kind {
                        ExprKind::Str(name) => ExprKind::Field(Box::new(e), name),
                        _ => ExprKind::Index(Box::new(e), Box::new(key)),
                    }
                }
                Tok::Colon | Tok::LParen => {
                    let message = "only a function with a name can be called";
                    return Err(self.error(message.into()));
                }
                _ => break,
            };
            e = self.make(line, kind);
        }
        Ok(e)
    }

    fn call_args(&mut self) -> Result<Vec<Expr>, CompileError> {
        let line = self.line();
        let kind = match self.next() {
            Tok::Str(s) => ExprKind::Str(s),
            Tok::LBrace => ExprKind::Table(self.table()?),
            _ => {
                if self.accept(&Tok::RParen) {
                    return Ok(Vec::new());
                }
                let args = self.expr_list()?;
                self.expect(Tok::RParen, "to close the call")?;
                return Ok(args);
            }
        };
        Ok(vec![self.make(line, kind)])
    }

    /// After `{`
    fn table(&mut self) -> Result<Vec<(Key, Expr)>, CompileError> {
        let mut fields = Vec::new();
        while !self.accept(&Tok::RBrace) {
            let key = if self.accept(&Tok::LBracket) {
                let key = match self.expr()?.kind {
                    ExprKind::Str(name) => Key::Name(name),
                    ExprKind::Int(n @ 1..=8192) => Key::Number(n),
                    _ => return Err(self.error("a key is a number from 1 to 8192".into())),
                };
                self.expect(Tok::RBracket, "to close `[`")?;
                self.expect(Tok::Assign, "after a table key")?;
                key
            } else if matches!(self.peek(), Tok::Name(_)) && self.peek_at(1) == &Tok::Assign {
                let key = self.name("")?;
                self.next();
                Key::Name(key)
            } else {
                Key::Next
            };
            fields.push((key, self.nested(Self::expr)?));
            if !self.accept(&Tok::Comma) && !self.accept(&Tok::Semi) {
                self.expect(Tok::RBrace, "to close the table")?;
                break;
            }
        }
        Ok(fields)
    }
}

fn assignable(e: &Expr) -> bool {
    matches!(
        e.kind,
        ExprKind::Var(_) | ExprKind::Field(..) | ExprKind::Index(..)
    )
}
