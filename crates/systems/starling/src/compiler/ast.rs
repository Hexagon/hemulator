//! The parsed program. Names are already resolved: a variable is a number, either of a
//! local one of its function or of a global one.

use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    IntDiv,
    Mod,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Var {
    Local(usize),
    Global(usize),
}

#[derive(Debug, Clone)]
pub struct Expr {
    /// A number of its own, for what the type checker finds out
    pub id: usize,
    pub line: u32,
    pub kind: ExprKind,
}

/// One value of a table
#[derive(Debug, Clone)]
pub enum Key {
    /// The next number
    Next,
    Number(i32),
    Name(Rc<str>),
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Nil,
    Bool(bool),
    Int(i32),
    /// 16.16 bits
    Fixed(i32),
    Str(Rc<str>),
    Var(Var),
    Field(Box<Expr>, Rc<str>),
    Index(Box<Expr>, Box<Expr>),
    Call(Rc<str>, Vec<Expr>),
    Table(Vec<(Key, Expr)>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Len(Box<Expr>),
}

#[derive(Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: u32,
}

pub type Block = Vec<Stmt>;

#[derive(Debug)]
pub enum StmtKind {
    /// Give values to variables, all at once
    Assign(Vec<Expr>, Vec<Expr>),
    OpAssign(Expr, BinOp, Expr),
    Expr(Expr),
    If(Vec<(Expr, Block)>, Option<Block>),
    While(Expr, Block),
    Repeat(Block, Expr),
    For {
        var: usize,
        /// A hidden variable for the end
        limit: usize,
        start: Expr,
        end: Expr,
        step: Expr,
        body: Block,
    },
    /// `for index, value in ipairs(list)`
    Each {
        index: usize,
        value: usize,
        /// A hidden variable for the list
        list: usize,
        source: Expr,
        body: Block,
    },
    Return(Option<Expr>),
    Break,
}

#[derive(Debug)]
pub struct Function {
    pub name: Rc<str>,
    pub line: u32,
    pub params: usize,
    /// Names of the local variables, with the parameters first
    pub locals: Vec<Rc<str>>,
    pub body: Block,
}

#[derive(Debug, Default)]
pub struct Program {
    /// The first one is the code outside of the functions
    pub functions: Vec<Function>,
    pub globals: Vec<Rc<str>>,
    /// Number of expressions
    pub exprs: usize,
}
