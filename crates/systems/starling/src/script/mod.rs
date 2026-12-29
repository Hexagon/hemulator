//! The Starling-16's script language: a small language in the style of Lua.
//! A game is the text of a program; the console runs its main code once,
//! then calls its `update()` and `draw()` functions every frame.

pub mod ast;
pub mod lexer;
pub mod parser;
pub mod value;
pub mod vm;

use std::fmt;
use std::sync::Arc;

/// A mistake in a program, or a problem while it runs, on a line of it
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptError {
    pub line: u32,
    pub message: String,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Parse a program's text
pub fn compile(src: &str) -> Result<Arc<ast::FuncProto>, ScriptError> {
    parser::parse(lexer::lex(src)?)
}
