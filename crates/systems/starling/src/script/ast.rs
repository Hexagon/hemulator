//! The parsed program. Names are already resolved: a local variable is a slot
//! of its function's frame, a variable of an enclosing function is one of the
//! function's captured cells, anything else is global.

use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq)]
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

#[derive(Debug)]
pub enum Expr {
    Nil,
    Bool(bool),
    Num(f64),
    Str(Arc<str>),
    Local(usize),
    Upval(usize),
    Global(Arc<str>),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    /// `object:name(args)`: the object is passed first
    Method(Box<Expr>, Arc<str>, Vec<Expr>),
    Func(Arc<FuncProto>),
    Table(Vec<(Option<Expr>, Expr)>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Len(Box<Expr>),
}

/// Where a function finds a captured variable when it is created: a slot of
/// the function around it, or one of that function's own captured cells
#[derive(Debug, Clone, Copy)]
pub enum UpSource {
    Local(usize),
    Upval(usize),
}

#[derive(Debug)]
pub struct FuncProto {
    pub name: Arc<str>,
    pub params: usize,
    pub slots: usize,
    pub upvals: Vec<UpSource>,
    pub body: Block,
}

#[derive(Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: u32,
}

pub type Block = Vec<Stmt>;

#[derive(Debug)]
pub enum StmtKind {
    Local(Vec<usize>, Vec<Expr>),
    Assign(Vec<Expr>, Vec<Expr>),
    OpAssign(Expr, BinOp, Expr),
    Expr(Expr),
    If(Vec<(Expr, Block)>, Option<Block>),
    While(Expr, Block),
    Repeat(Block, Expr),
    NumFor {
        slot: usize,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
        body: Block,
    },
    /// `for k, v in pairs(t)` and `for i, v in ipairs(t)`
    Pairs {
        key: usize,
        value: Option<usize>,
        table: Expr,
        ordered: bool,
        body: Block,
    },
    Return(Option<Expr>),
    Break,
    Do(Block),
}
