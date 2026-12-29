//! Turns the text of a program into tokens.

use super::CompileError;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Int(i32),
    /// 16.16 bits
    Fixed(i32),
    Str(Rc<str>),
    Name(Rc<str>),
    // Keywords
    And,
    Break,
    Do,
    Else,
    Elseif,
    End,
    False,
    For,
    Function,
    If,
    In,
    Local,
    Nil,
    Not,
    Or,
    Repeat,
    Return,
    Then,
    True,
    Until,
    While,
    // Symbols
    Plus,
    Minus,
    Star,
    Slash,
    SlashSlash,
    Percent,
    Caret,
    Hash,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Assign,
    PlusAssign,
    MinusAssign,
    StarAssign,
    SlashAssign,
    PercentAssign,
    Concat,
    ConcatAssign,
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Semi,
    Colon,
    Comma,
    Dot,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
}

fn keyword(name: &str) -> Option<Tok> {
    Some(match name {
        "and" => Tok::And,
        "break" => Tok::Break,
        "do" => Tok::Do,
        "else" => Tok::Else,
        "elseif" => Tok::Elseif,
        "end" => Tok::End,
        "false" => Tok::False,
        "for" => Tok::For,
        "function" => Tok::Function,
        "if" => Tok::If,
        "in" => Tok::In,
        "local" => Tok::Local,
        "nil" => Tok::Nil,
        "not" => Tok::Not,
        "or" => Tok::Or,
        "repeat" => Tok::Repeat,
        "return" => Tok::Return,
        "then" => Tok::Then,
        "true" => Tok::True,
        "until" => Tok::Until,
        "while" => Tok::While,
        _ => return None,
    })
}

pub fn lex(src: &str) -> Result<Vec<Token>, CompileError> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    let err = |line: u32, msg: String| CompileError { line, message: msg };
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // Comments: -- to the end of the line, or --[[ ... ]]
        if c == '-' && chars.get(i + 1) == Some(&'-') {
            if chars.get(i + 2) == Some(&'[') && chars.get(i + 3) == Some(&'[') {
                i += 4;
                while i < chars.len() && !(chars[i] == ']' && chars.get(i + 1) == Some(&']')) {
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 2;
            } else {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            continue;
        }
        let start_line = line;
        let push = |out: &mut Vec<Token>, tok: Tok| {
            out.push(Token {
                tok,
                line: start_line,
            })
        };
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            let is_hex = c == '0' && matches!(chars.get(i + 1), Some('x' | 'X'));
            if is_hex {
                i += 2;
            }
            while let Some(&c) = chars.get(i) {
                // `..` after a number is the join operator.
                let is_point = c == '.' && !is_hex && chars.get(i + 1) != Some(&'.');
                if !(c.is_ascii_alphanumeric() || is_point) {
                    break;
                }
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            let tok = number(&text).map_err(|message| err(line, message))?;
            push(&mut out, tok);
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let name: String = chars[start..i].iter().collect();
            let tok = keyword(&name).unwrap_or_else(|| Tok::Name(name.into()));
            push(&mut out, tok);
            continue;
        }
        if c == '"' || c == '\'' {
            i += 1;
            let mut s = String::new();
            loop {
                let Some(&ch) = chars.get(i) else {
                    return Err(err(start_line, "a text has no closing quote".into()));
                };
                i += 1;
                match ch {
                    '\n' => return Err(err(start_line, "a text has no closing quote".into())),
                    '\\' => {
                        let esc = chars.get(i).copied().unwrap_or('\\');
                        i += 1;
                        s.push(match esc {
                            'n' => '\n',
                            't' => '\t',
                            other => other,
                        });
                    }
                    ch if ch == c => break,
                    ch => s.push(ch),
                }
            }
            push(&mut out, Tok::Str(s.into()));
            continue;
        }
        let next = chars.get(i + 1).copied();
        let (tok, len) = match (c, next) {
            ('=', Some('=')) => (Tok::Eq, 2),
            ('~', Some('=')) | ('!', Some('=')) => (Tok::Ne, 2),
            ('<', Some('=')) => (Tok::Le, 2),
            ('>', Some('=')) => (Tok::Ge, 2),
            ('+', Some('=')) => (Tok::PlusAssign, 2),
            ('-', Some('=')) => (Tok::MinusAssign, 2),
            ('*', Some('=')) => (Tok::StarAssign, 2),
            ('/', Some('=')) => (Tok::SlashAssign, 2),
            ('%', Some('=')) => (Tok::PercentAssign, 2),
            ('/', Some('/')) => (Tok::SlashSlash, 2),
            ('.', Some('.')) => {
                if chars.get(i + 2) == Some(&'=') {
                    (Tok::ConcatAssign, 3)
                } else {
                    (Tok::Concat, 2)
                }
            }
            ('+', _) => (Tok::Plus, 1),
            ('-', _) => (Tok::Minus, 1),
            ('*', _) => (Tok::Star, 1),
            ('/', _) => (Tok::Slash, 1),
            ('%', _) => (Tok::Percent, 1),
            ('^', _) => (Tok::Caret, 1),
            ('#', _) => (Tok::Hash, 1),
            ('<', _) => (Tok::Lt, 1),
            ('>', _) => (Tok::Gt, 1),
            ('=', _) => (Tok::Assign, 1),
            ('(', _) => (Tok::LParen, 1),
            (')', _) => (Tok::RParen, 1),
            ('{', _) => (Tok::LBrace, 1),
            ('}', _) => (Tok::RBrace, 1),
            ('[', _) => (Tok::LBracket, 1),
            (']', _) => (Tok::RBracket, 1),
            (';', _) => (Tok::Semi, 1),
            (':', _) => (Tok::Colon, 1),
            (',', _) => (Tok::Comma, 1),
            ('.', _) => (Tok::Dot, 1),
            _ => return Err(err(line, format!("unexpected `{c}`"))),
        };
        push(&mut out, tok);
        i += len;
    }
    out.push(Token {
        tok: Tok::Eof,
        line,
    });
    Ok(out)
}

/// Whole numbers have 32 bits. Hex numbers can use the top one of them.
fn number(text: &str) -> Result<Tok, String> {
    if let Some(digits) = text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        let val = u32::from_str_radix(digits, 16);
        return match val {
            Ok(val) => Ok(Tok::Int(val as i32)),
            Err(_) => Err(format!("`{text}` is not a hex number")),
        };
    }
    if let Ok(val) = text.parse::<i64>() {
        return match i32::try_from(val) {
            Ok(val) => Ok(Tok::Int(val)),
            Err(_) => Err(format!("`{text}` is too big: the largest is 2147483647")),
        };
    }
    match text.parse::<f64>() {
        Ok(val) if val < 32768.0 => Ok(Tok::Fixed((val * 65536.0).round() as i32)),
        Ok(_) => Err(format!(
            "`{text}` is too big: a number with a decimal point ends at 32767.9999"
        )),
        Err(_) => Err(format!("`{text}` is not a number")),
    }
}
