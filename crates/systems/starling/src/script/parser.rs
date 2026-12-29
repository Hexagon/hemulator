//! Turns tokens into a program, resolving every name on the way.

use super::ast::{BinOp, Block, Expr, FuncProto, Stmt, StmtKind, UpSource};
use super::lexer::{Tok, Token};
use super::ScriptError;
use std::sync::Arc;

/// What the parser knows about a function being parsed
struct FuncState {
    scopes: Vec<Vec<(Arc<str>, usize)>>,
    slots: usize,
    upvals: Vec<(Arc<str>, UpSource)>,
}

impl FuncState {
    fn new() -> Self {
        Self {
            scopes: vec![Vec::new()],
            slots: 0,
            upvals: Vec::new(),
        }
    }

    fn find_local(&self, name: &str) -> Option<usize> {
        self.scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev())
            .find(|(n, _)| &**n == name)
            .map(|&(_, slot)| slot)
    }
}

/// Expressions and blocks within each other, and operators in a row
const MAX_DEPTH: usize = 100;

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
    funcs: Vec<FuncState>,
}

/// Parse a whole program: the code that runs once when the game starts
pub fn parse(tokens: Vec<Token>) -> Result<Arc<FuncProto>, ScriptError> {
    let mut p = Parser {
        tokens,
        pos: 0,
        depth: 0,
        funcs: vec![FuncState::new()],
    };
    let body = p.block()?;
    if p.peek() != &Tok::Eof {
        return Err(p.error(format!("did not expect {}", describe(p.peek()))));
    }
    let state = p.funcs.pop().unwrap();
    Ok(Arc::new(FuncProto {
        name: "main".into(),
        params: 0,
        slots: state.slots,
        upvals: Vec::new(),
        body,
    }))
}

fn describe(tok: &Tok) -> String {
    match tok {
        Tok::Num(n) => format!("the number {n}"),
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
        Tok::Num(_) | Tok::Str(_) | Tok::Name(_) | Tok::Eof => "?",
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

    fn error(&self, message: String) -> ScriptError {
        ScriptError {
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

    fn expect(&mut self, tok: Tok, context: &str) -> Result<(), ScriptError> {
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

    fn name(&mut self, context: &str) -> Result<Arc<str>, ScriptError> {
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

    // ---- Names ----

    fn func(&mut self) -> &mut FuncState {
        self.funcs.last_mut().unwrap()
    }

    fn declare(&mut self, name: Arc<str>) -> usize {
        let f = self.func();
        let slot = f.slots;
        f.slots += 1;
        f.scopes.last_mut().unwrap().push((name, slot));
        slot
    }

    fn push_scope(&mut self) {
        self.func().scopes.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        self.func().scopes.pop();
    }

    fn resolve(&mut self, name: Arc<str>) -> Expr {
        let top = self.funcs.len() - 1;
        if let Some(slot) = self.funcs[top].find_local(&name) {
            return Expr::Local(slot);
        }
        match self.find_upval(top, &name) {
            Some(i) => Expr::Upval(i),
            None => Expr::Global(name),
        }
    }

    /// The captured cell of function `fi` for `name`, made if needed
    fn find_upval(&mut self, fi: usize, name: &Arc<str>) -> Option<usize> {
        if let Some(i) = self.funcs[fi].upvals.iter().position(|(n, _)| n == name) {
            return Some(i);
        }
        if fi == 0 {
            return None;
        }
        let source = if let Some(slot) = self.funcs[fi - 1].find_local(name) {
            UpSource::Local(slot)
        } else {
            UpSource::Upval(self.find_upval(fi - 1, name)?)
        };
        self.funcs[fi].upvals.push((name.clone(), source));
        Some(self.funcs[fi].upvals.len() - 1)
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
        parse: impl FnOnce(&mut Self) -> Result<T, ScriptError>,
    ) -> Result<T, ScriptError> {
        self.check(self.depth)?;
        self.depth += 1;
        let result = parse(self);
        self.depth -= 1;
        result
    }

    fn check(&self, depth: usize) -> Result<(), ScriptError> {
        if depth >= MAX_DEPTH {
            return Err(self.error("this is too long or too deep: split it up".into()));
        }
        Ok(())
    }

    fn block(&mut self) -> Result<Block, ScriptError> {
        self.nested(Self::statements)
    }

    fn statements(&mut self) -> Result<Block, ScriptError> {
        let mut stmts = Vec::new();
        while !self.block_end() {
            if self.accept(&Tok::Semi) {
                continue;
            }
            let is_return = self.peek() == &Tok::Return;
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

    fn scoped_block(&mut self) -> Result<Block, ScriptError> {
        self.push_scope();
        let block = self.block();
        self.pop_scope();
        block
    }

    fn statement(&mut self) -> Result<Stmt, ScriptError> {
        let line = self.line();
        let kind = match self.peek().clone() {
            Tok::Local => {
                self.next();
                if self.accept(&Tok::Function) {
                    let name = self.name("after `local function`")?;
                    let slot = self.declare(name.clone());
                    let f = self.function_body(name, false)?;
                    StmtKind::Local(vec![slot], vec![Expr::Func(f)])
                } else {
                    let mut names = vec![self.name("after `local`")?];
                    while self.accept(&Tok::Comma) {
                        names.push(self.name("after `,`")?);
                    }
                    let exprs = if self.accept(&Tok::Assign) {
                        self.expr_list()?
                    } else {
                        Vec::new()
                    };
                    // The new names are seen only after their values
                    let slots = names.into_iter().map(|n| self.declare(n)).collect();
                    StmtKind::Local(slots, exprs)
                }
            }
            Tok::Function => {
                self.next();
                let first = self.name("after `function`")?;
                let mut target = self.resolve(first.clone());
                let mut full = first.to_string();
                let mut method = false;
                loop {
                    if self.accept(&Tok::Dot) {
                        let key = self.name("after `.`")?;
                        full = format!("{full}.{key}");
                        target = Expr::Index(Box::new(target), Box::new(Expr::Str(key)));
                    } else if self.accept(&Tok::Colon) {
                        let key = self.name("after `:`")?;
                        full = format!("{full}:{key}");
                        target = Expr::Index(Box::new(target), Box::new(Expr::Str(key)));
                        method = true;
                        break;
                    } else {
                        break;
                    }
                }
                let f = self.function_body(full.into(), method)?;
                StmtKind::Assign(vec![target], vec![Expr::Func(f)])
            }
            Tok::If => {
                self.next();
                let mut arms = Vec::new();
                let cond = self.expr()?;
                self.expect(Tok::Then, "after the condition of `if`")?;
                arms.push((cond, self.scoped_block()?));
                let mut other = None;
                loop {
                    if self.accept(&Tok::Elseif) {
                        let cond = self.expr()?;
                        self.expect(Tok::Then, "after the condition of `elseif`")?;
                        arms.push((cond, self.scoped_block()?));
                    } else if self.accept(&Tok::Else) {
                        other = Some(self.scoped_block()?);
                        self.expect(Tok::End, "to close `if`")?;
                        break;
                    } else {
                        self.expect(Tok::End, "to close `if`")?;
                        break;
                    }
                }
                StmtKind::If(arms, other)
            }
            Tok::While => {
                self.next();
                let cond = self.expr()?;
                self.expect(Tok::Do, "after the condition of `while`")?;
                let body = self.scoped_block()?;
                self.expect(Tok::End, "to close `while`")?;
                StmtKind::While(cond, body)
            }
            Tok::Repeat => {
                self.next();
                self.push_scope();
                let body = self.block()?;
                self.expect(Tok::Until, "to close `repeat`")?;
                let cond = self.expr();
                self.pop_scope();
                StmtKind::Repeat(body, cond?)
            }
            Tok::For => {
                self.next();
                let first = self.name("after `for`")?;
                if self.accept(&Tok::Assign) {
                    let start = self.expr()?;
                    self.expect(Tok::Comma, "after the start of `for`")?;
                    let end = self.expr()?;
                    let step = if self.accept(&Tok::Comma) {
                        Some(self.expr()?)
                    } else {
                        None
                    };
                    self.expect(Tok::Do, "in `for`")?;
                    self.push_scope();
                    let slot = self.declare(first);
                    let body = self.block();
                    self.pop_scope();
                    self.expect(Tok::End, "to close `for`")?;
                    StmtKind::NumFor {
                        slot,
                        start,
                        end,
                        step,
                        body: body?,
                    }
                } else {
                    let second = if self.accept(&Tok::Comma) {
                        Some(self.name("after `,` in `for`")?)
                    } else {
                        None
                    };
                    self.expect(Tok::In, "in `for`")?;
                    let ordered = match self.next() {
                        Tok::Name(n) if &*n == "pairs" => false,
                        Tok::Name(n) if &*n == "ipairs" => true,
                        _ => {
                            self.pos -= 1;
                            return Err(self.error(
                                "`for ... in` needs `pairs(table)` or `ipairs(table)`".into(),
                            ));
                        }
                    };
                    self.expect(Tok::LParen, "after pairs")?;
                    let table = self.expr()?;
                    self.expect(Tok::RParen, "after the table")?;
                    self.expect(Tok::Do, "in `for`")?;
                    self.push_scope();
                    let key = self.declare(first);
                    let value = second.map(|n| self.declare(n));
                    let body = self.block();
                    self.pop_scope();
                    self.expect(Tok::End, "to close `for`")?;
                    StmtKind::Pairs {
                        key,
                        value,
                        table,
                        ordered,
                        body: body?,
                    }
                }
            }
            Tok::Do => {
                self.next();
                let body = self.scoped_block()?;
                self.expect(Tok::End, "to close `do`")?;
                StmtKind::Do(body)
            }
            Tok::Return => {
                self.next();
                if self.block_end() || self.peek() == &Tok::Semi {
                    StmtKind::Return(None)
                } else {
                    StmtKind::Return(Some(self.expr()?))
                }
            }
            Tok::Break => {
                self.next();
                StmtKind::Break
            }
            _ => self.expr_statement()?,
        };
        Ok(Stmt { kind, line })
    }

    fn expr_statement(&mut self) -> Result<StmtKind, ScriptError> {
        let first = self.suffixed()?;
        let op = match self.peek() {
            Tok::PlusAssign => Some(BinOp::Add),
            Tok::MinusAssign => Some(BinOp::Sub),
            Tok::StarAssign => Some(BinOp::Mul),
            Tok::SlashAssign => Some(BinOp::Div),
            Tok::ConcatAssign => Some(BinOp::Concat),
            _ => None,
        };
        if let Some(op) = op {
            self.next();
            assignable(&first).then_some(()).ok_or_else(|| {
                self.error("only a variable or a table field can be changed".into())
            })?;
            let value = self.expr()?;
            return Ok(StmtKind::OpAssign(first, op, value));
        }
        if matches!(self.peek(), Tok::Assign | Tok::Comma) {
            let mut targets = vec![first];
            while self.accept(&Tok::Comma) {
                targets.push(self.suffixed()?);
            }
            self.expect(Tok::Assign, "in the assignment")?;
            if !targets.iter().all(assignable) {
                return Err(self.error("only a variable or a table field can be set".into()));
            }
            let values = self.expr_list()?;
            return Ok(StmtKind::Assign(targets, values));
        }
        match first {
            Expr::Call(..) | Expr::Method(..) => Ok(StmtKind::Expr(first)),
            _ => Err(self.error(format!(
                "this does nothing: a line should set something or call a function{}",
                match self.peek() {
                    Tok::Eof => String::new(),
                    other => format!(" (found {} after it)", describe(other)),
                }
            ))),
        }
    }

    fn expr_list(&mut self) -> Result<Vec<Expr>, ScriptError> {
        let mut list = vec![self.expr()?];
        while self.accept(&Tok::Comma) {
            list.push(self.expr()?);
        }
        Ok(list)
    }

    fn function_body(
        &mut self,
        name: Arc<str>,
        method: bool,
    ) -> Result<Arc<FuncProto>, ScriptError> {
        self.expect(Tok::LParen, "before the parameters")?;
        self.funcs.push(FuncState::new());
        let result = (|| {
            let mut params = 0;
            if method {
                self.declare("self".into());
                params += 1;
            }
            if !self.accept(&Tok::RParen) {
                loop {
                    let p = self.name("as a parameter")?;
                    self.declare(p);
                    params += 1;
                    if self.accept(&Tok::RParen) {
                        break;
                    }
                    self.expect(Tok::Comma, "between parameters")?;
                }
            }
            let body = self.block()?;
            self.expect(Tok::End, "to close `function`")?;
            Ok((params, body))
        })();
        let state = self.funcs.pop().unwrap();
        let (params, body) = result?;
        Ok(Arc::new(FuncProto {
            name,
            params,
            slots: state.slots,
            upvals: state.upvals.into_iter().map(|(_, s)| s).collect(),
            body,
        }))
    }

    // ---- Expressions ----

    pub fn expr(&mut self) -> Result<Expr, ScriptError> {
        self.binary(0)
    }

    fn binary(&mut self, min_prec: u8) -> Result<Expr, ScriptError> {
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
            let op = self.next();
            let next_min = if right_assoc { prec } else { prec + 1 };
            let right = if op == Tok::Caret {
                // -x^2 is -(x^2), but 2^-1 works
                self.nested(Self::power_operand)?
            } else {
                self.nested(|p| p.binary(next_min))?
            };
            let (l, r) = (Box::new(left), Box::new(right));
            left = match op {
                Tok::Or => Expr::Or(l, r),
                Tok::And => Expr::And(l, r),
                Tok::Eq => Expr::Bin(BinOp::Eq, l, r),
                Tok::Ne => Expr::Bin(BinOp::Ne, l, r),
                Tok::Lt => Expr::Bin(BinOp::Lt, l, r),
                Tok::Le => Expr::Bin(BinOp::Le, l, r),
                Tok::Gt => Expr::Bin(BinOp::Gt, l, r),
                Tok::Ge => Expr::Bin(BinOp::Ge, l, r),
                Tok::Concat => Expr::Bin(BinOp::Concat, l, r),
                Tok::Plus => Expr::Bin(BinOp::Add, l, r),
                Tok::Minus => Expr::Bin(BinOp::Sub, l, r),
                Tok::Star => Expr::Bin(BinOp::Mul, l, r),
                Tok::Slash => Expr::Bin(BinOp::Div, l, r),
                Tok::SlashSlash => Expr::Bin(BinOp::IntDiv, l, r),
                Tok::Percent => Expr::Bin(BinOp::Mod, l, r),
                _ => Expr::Bin(BinOp::Pow, l, r),
            };
        }
        Ok(left)
    }

    fn power_operand(&mut self) -> Result<Expr, ScriptError> {
        if self.accept(&Tok::Minus) {
            return Ok(Expr::Neg(Box::new(self.nested(Self::power_operand)?)));
        }
        let base = self.suffixed()?;
        if self.accept(&Tok::Caret) {
            let exp = self.nested(Self::power_operand)?;
            return Ok(Expr::Bin(BinOp::Pow, Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<Expr, ScriptError> {
        let make: fn(Box<Expr>) -> Expr = match self.peek() {
            Tok::Not => Expr::Not,
            Tok::Minus => Expr::Neg,
            Tok::Hash => Expr::Len,
            _ => return self.power(),
        };
        self.next();
        // Unary operators bind tighter than everything but ^
        let operand = self.nested(Self::unary)?;
        Ok(make(Box::new(operand)))
    }

    fn power(&mut self) -> Result<Expr, ScriptError> {
        let base = self.suffixed()?;
        if self.accept(&Tok::Caret) {
            let exp = self.nested(Self::power_operand)?;
            return Ok(Expr::Bin(BinOp::Pow, Box::new(base), Box::new(exp)));
        }
        Ok(base)
    }

    fn primary(&mut self) -> Result<Expr, ScriptError> {
        let line = self.line();
        Ok(match self.next() {
            Tok::Nil => Expr::Nil,
            Tok::True => Expr::Bool(true),
            Tok::False => Expr::Bool(false),
            Tok::Num(n) => Expr::Num(n),
            Tok::Str(s) => Expr::Str(s),
            Tok::Name(n) => self.resolve(n),
            Tok::LParen => {
                let e = self.expr()?;
                self.expect(Tok::RParen, "to close `(`")?;
                e
            }
            Tok::Function => {
                Expr::Func(self.function_body(format!("function on line {line}").into(), false)?)
            }
            Tok::LBrace => self.table()?,
            other => {
                self.pos -= 1;
                return Err(self.error(format!("expected a value, found {}", describe(&other))));
            }
        })
    }

    fn suffixed(&mut self) -> Result<Expr, ScriptError> {
        let mut e = self.primary()?;
        for count in 0.. {
            self.check(count)?;
            match self.peek() {
                Tok::Dot => {
                    self.next();
                    let key = self.name("after `.`")?;
                    e = Expr::Index(Box::new(e), Box::new(Expr::Str(key)));
                }
                Tok::LBracket => {
                    self.next();
                    let key = self.expr()?;
                    self.expect(Tok::RBracket, "to close `[`")?;
                    e = Expr::Index(Box::new(e), Box::new(key));
                }
                Tok::Colon => {
                    // Not `::`, and a method call must follow
                    if !matches!(self.peek_at(1), Tok::Name(_)) {
                        break;
                    }
                    self.next();
                    let name = self.name("after `:`")?;
                    let args = self.call_args()?;
                    e = Expr::Method(Box::new(e), name, args);
                }
                Tok::LParen | Tok::Str(_) | Tok::LBrace => {
                    let args = self.call_args()?;
                    e = Expr::Call(Box::new(e), args);
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn call_args(&mut self) -> Result<Vec<Expr>, ScriptError> {
        match self.next() {
            Tok::Str(s) => Ok(vec![Expr::Str(s)]),
            Tok::LBrace => Ok(vec![self.table()?]),
            Tok::LParen => {
                if self.accept(&Tok::RParen) {
                    return Ok(Vec::new());
                }
                let args = self.expr_list()?;
                self.expect(Tok::RParen, "to close the call")?;
                Ok(args)
            }
            other => {
                self.pos -= 1;
                Err(self.error(format!("expected `(`, found {}", describe(&other))))
            }
        }
    }

    /// After `{`
    fn table(&mut self) -> Result<Expr, ScriptError> {
        let mut fields = Vec::new();
        while !self.accept(&Tok::RBrace) {
            if self.accept(&Tok::LBracket) {
                let key = self.expr()?;
                self.expect(Tok::RBracket, "to close `[`")?;
                self.expect(Tok::Assign, "after a table key")?;
                fields.push((Some(key), self.expr()?));
            } else if matches!(self.peek(), Tok::Name(_)) && self.peek_at(1) == &Tok::Assign {
                let key = self.name("")?;
                self.next();
                fields.push((Some(Expr::Str(key)), self.expr()?));
            } else {
                fields.push((None, self.expr()?));
            }
            if !self.accept(&Tok::Comma) && !self.accept(&Tok::Semi) {
                self.expect(Tok::RBrace, "to close the table")?;
                break;
            }
        }
        Ok(Expr::Table(fields))
    }
}

fn assignable(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Local(_) | Expr::Upval(_) | Expr::Global(_) | Expr::Index(..)
    )
}
