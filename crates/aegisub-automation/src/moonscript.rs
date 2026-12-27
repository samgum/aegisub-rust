//! Self-contained pure-Rust MoonScript-to-Lua 5.4 transpiler for Automation 4 `.moon` scripts.
//!
//! Supports the MoonScript language features used across Aegisub Automation 4 scripts
//! (including the upstream `assets/automation/autoload/select-overlaps.moon`):
//! - Indentation-based blocks, `export` declarations, and automatic lexical `local` scoping
//! - Arrow (`->`) and fat-arrow (`=>`) functions with default parameters, `@param` self-assignment,
//!   and implicit returns (including through `if`/`elseif`/`else` and comprehensions)
//! - `if` / `unless` / `elseif` / `else` as both statements and value expressions
//! - Postfix conditionals (`return x if cond`, `break unless cond`)
//! - List comprehensions `[expr for ... when ...]` and table comprehensions `{k, v for ... when ...}`
//! - `for v in *list` table value loops, generic `for ... in ...`, numeric `for i = a, b, c`, `while`, `continue`
//! - Unparenthesized function calls (`tr"..."`, `aegisub.register_macro a, b, c`), zero-arg `f!`,
//!   method calls (`obj\method args`), `@field` / `@@field`
//! - Compound assignments (`+=`, `-=`, `*=`, `/=`, `%=`, `..=`, `or=`, `and=`), `!=` -> `~=`
//! - `import a, b from tbl` destructuring, double-quoted string interpolation `"#{expr}"`,
//!   and `class Name [extends Base]` declarations.

use std::collections::HashSet;
use std::path::Path;

use crate::types::{AutomationError, Result};

/// Returns `true` if `path` has a `.moon` extension (case-insensitive).
pub fn is_moonscript_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("moon"))
}

/// Compile MoonScript source code into executable Lua 5.4 source code.
pub fn compile_moonscript_to_lua(source: &str) -> Result<String> {
    let clean = source.strip_prefix('\u{FEFF}').unwrap_or(source);
    let normalized = clean.replace("\r\n", "\n").replace('\r', "\n");
    let tokens = Lexer::new(&normalized).tokenize()?;
    let stmts = Parser::new(tokens).parse_program()?;
    let mut codegen = Codegen::new();
    codegen.emit_program(&stmts);
    Ok(codegen.finish())
}

// ============================================================================
// Lexer
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
enum InterpPart {
    Literal(String),
    Expr(String),
}

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    Ident(String),
    Number(String),
    /// Complete Lua-ready string literal including quotes or `[[...]]`.
    StringLit(String),
    /// Double-quoted string containing one or more `#{...}` interpolations.
    InterpString(Vec<InterpPart>),

    // Keywords
    And,
    Break,
    Class,
    Continue,
    Do,
    Else,
    Elseif,
    Export,
    Extends,
    False,
    For,
    From,
    If,
    Import,
    In,
    Local,
    Nil,
    Not,
    Or,
    Return,
    Then,
    True,
    Unless,
    When,
    While,
    As,

    // Operators & punctuation
    Arrow,    // ->
    FatArrow, // =>
    Plus,
    Minus,
    Star,
    Slash,
    FloorDiv, // //
    Percent,
    Caret,
    Hash,
    Amp,
    Pipe,
    Tilde,
    Shl, // <<
    Shr, // >>
    Eq,
    EqEq,
    NotEq, // != or ~=
    Lt,
    Le,
    Gt,
    Ge,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    ConcatEq,
    OrEq,
    AndEq,
    Concat, // ..
    Vararg, // ...
    Dot,
    Comma,
    Colon,
    Semi,
    Bang,
    Backslash,
    At,
    AtAt,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,

    // Structural indentation tokens
    Newline,
    Indent,
    Dedent,
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    space_before: bool,
    line: usize,
}

struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
    line: usize,
    indent_stack: Vec<usize>,
    has_emitted: bool,
}

impl<'a> Lexer<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
            line: 1,
            indent_stack: vec![0],
            has_emitted: false,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn err(&self, msg: impl Into<String>) -> AutomationError {
        AutomationError::ScriptLoad(format!(
            "MoonScript lex error at line {}: {}",
            self.line,
            msg.into()
        ))
    }

    fn tokenize(mut self) -> Result<Vec<Token>> {
        let mut tokens = Vec::new();
        let mut at_line_start = true;
        let mut space_before = false;

        while self.pos < self.bytes.len() {
            if at_line_start {
                let mut col = 0usize;
                while let Some(b) = self.peek() {
                    if b == b' ' {
                        col += 1;
                        self.pos += 1;
                    } else if b == b'\t' {
                        col += 4;
                        self.pos += 1;
                    } else {
                        break;
                    }
                }

                // Blank line
                if self.peek().is_none() {
                    break;
                }
                if self.peek() == Some(b'\n') {
                    self.pos += 1;
                    self.line += 1;
                    continue;
                }
                // Comment-only line
                if self.peek() == Some(b'-') && self.peek_at(1) == Some(b'-') {
                    self.skip_comment()?;
                    if self.peek() == Some(b'\n') {
                        self.pos += 1;
                        self.line += 1;
                    }
                    continue;
                }

                // Emit Indent / Dedent / Newline based on column change
                let top = *self.indent_stack.last().unwrap_or(&0);
                if col > top {
                    self.indent_stack.push(col);
                    tokens.push(Token {
                        kind: TokenKind::Indent,
                        space_before: false,
                        line: self.line,
                    });
                } else if col < top {
                    while *self.indent_stack.last().unwrap_or(&0) > col {
                        self.indent_stack.pop();
                        tokens.push(Token {
                            kind: TokenKind::Dedent,
                            space_before: false,
                            line: self.line,
                        });
                    }
                    tokens.push(Token {
                        kind: TokenKind::Newline,
                        space_before: false,
                        line: self.line,
                    });
                } else if self.has_emitted {
                    tokens.push(Token {
                        kind: TokenKind::Newline,
                        space_before: false,
                        line: self.line,
                    });
                }

                at_line_start = false;
                space_before = false;
                continue;
            }

            let b = self.bytes[self.pos];
            if b == b' ' || b == b'\t' {
                space_before = true;
                self.pos += 1;
                continue;
            }
            if b == b'\n' {
                self.pos += 1;
                self.line += 1;
                at_line_start = true;
                space_before = false;
                continue;
            }
            // Comment mid-line
            if b == b'-' && self.peek_at(1) == Some(b'-') {
                self.skip_comment()?;
                continue;
            }

            let tok_line = self.line;
            let kind = self.lex_token()?;
            tokens.push(Token {
                kind,
                space_before,
                line: tok_line,
            });
            self.has_emitted = true;
            space_before = false;
        }

        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            tokens.push(Token {
                kind: TokenKind::Dedent,
                space_before: false,
                line: self.line,
            });
        }
        tokens.push(Token {
            kind: TokenKind::Eof,
            space_before: false,
            line: self.line,
        });
        Ok(tokens)
    }

    fn check_long_bracket_open(&self, start: usize) -> Option<usize> {
        if self.bytes.get(start) != Some(&b'[') {
            return None;
        }
        let mut i = start + 1;
        let mut eqs = 0usize;
        while self.bytes.get(i) == Some(&b'=') {
            eqs += 1;
            i += 1;
        }
        if self.bytes.get(i) == Some(&b'[') {
            Some(eqs)
        } else {
            None
        }
    }

    fn skip_long_bracket(&mut self, eqs: usize) -> Result<String> {
        let start = self.pos;
        // Skip opening `[=*[`
        self.pos += 2 + eqs;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'\n' {
                self.line += 1;
                self.pos += 1;
                continue;
            }
            if b == b']' {
                let mut i = self.pos + 1;
                let mut count = 0usize;
                while count < eqs && self.bytes.get(i) == Some(&b'=') {
                    count += 1;
                    i += 1;
                }
                if count == eqs && self.bytes.get(i) == Some(&b']') {
                    self.pos = i + 1;
                    return Ok(self.src[start..self.pos].to_string());
                }
            }
            self.pos += 1;
        }
        Err(self.err("unterminated long bracket string or comment"))
    }

    fn skip_comment(&mut self) -> Result<()> {
        self.pos += 2; // skip `--`
        if let Some(eqs) = self.check_long_bracket_open(self.pos) {
            self.skip_long_bracket(eqs)?;
        } else {
            while let Some(b) = self.peek() {
                if b == b'\n' {
                    break;
                }
                self.pos += 1;
            }
        }
        Ok(())
    }

    fn lex_token(&mut self) -> Result<TokenKind> {
        let b = self.bytes[self.pos];

        // Long string `[[...]]` or `[=[...]=]`
        if b == b'[' {
            if let Some(eqs) = self.check_long_bracket_open(self.pos) {
                let raw = self.skip_long_bracket(eqs)?;
                return Ok(TokenKind::StringLit(raw));
            }
        }

        // Strings
        if b == b'\'' {
            return self.lex_single_string();
        }
        if b == b'"' {
            return self.lex_double_string();
        }

        // Numbers
        if b.is_ascii_digit()
            || (b == b'.' && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()))
        {
            return Ok(self.lex_number());
        }

        // Identifiers & keywords
        if b.is_ascii_alphabetic() || b == b'_' {
            return Ok(self.lex_ident_or_keyword());
        }

        // Multi-character & single-character operators
        let b1 = self.peek_at(1);
        let b2 = self.peek_at(2);

        match (b, b1, b2) {
            (b'.', Some(b'.'), Some(b'.')) => {
                self.pos += 3;
                return Ok(TokenKind::Vararg);
            }
            (b'.', Some(b'.'), Some(b'=')) => {
                self.pos += 3;
                return Ok(TokenKind::ConcatEq);
            }
            _ => {}
        }

        match (b, b1) {
            (b'-', Some(b'>')) => {
                self.pos += 2;
                Ok(TokenKind::Arrow)
            }
            (b'=', Some(b'>')) => {
                self.pos += 2;
                Ok(TokenKind::FatArrow)
            }
            (b'=', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::EqEq)
            }
            (b'!', Some(b'=')) | (b'~', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::NotEq)
            }
            (b'<', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::Le)
            }
            (b'>', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::Ge)
            }
            (b'<', Some(b'<')) => {
                self.pos += 2;
                Ok(TokenKind::Shl)
            }
            (b'>', Some(b'>')) => {
                self.pos += 2;
                Ok(TokenKind::Shr)
            }
            (b'/', Some(b'/')) => {
                self.pos += 2;
                Ok(TokenKind::FloorDiv)
            }
            (b'+', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::PlusEq)
            }
            (b'-', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::MinusEq)
            }
            (b'*', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::StarEq)
            }
            (b'/', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::SlashEq)
            }
            (b'%', Some(b'=')) => {
                self.pos += 2;
                Ok(TokenKind::PercentEq)
            }
            (b'.', Some(b'.')) => {
                self.pos += 2;
                Ok(TokenKind::Concat)
            }
            (b'@', Some(b'@')) => {
                self.pos += 2;
                Ok(TokenKind::AtAt)
            }
            _ => {
                self.pos += 1;
                match b {
                    b'+' => Ok(TokenKind::Plus),
                    b'-' => Ok(TokenKind::Minus),
                    b'*' => Ok(TokenKind::Star),
                    b'/' => Ok(TokenKind::Slash),
                    b'%' => Ok(TokenKind::Percent),
                    b'^' => Ok(TokenKind::Caret),
                    b'#' => Ok(TokenKind::Hash),
                    b'&' => Ok(TokenKind::Amp),
                    b'|' => Ok(TokenKind::Pipe),
                    b'~' => Ok(TokenKind::Tilde),
                    b'=' => Ok(TokenKind::Eq),
                    b'<' => Ok(TokenKind::Lt),
                    b'>' => Ok(TokenKind::Gt),
                    b'.' => Ok(TokenKind::Dot),
                    b',' => Ok(TokenKind::Comma),
                    b':' => Ok(TokenKind::Colon),
                    b';' => Ok(TokenKind::Semi),
                    b'!' => Ok(TokenKind::Bang),
                    b'\\' => Ok(TokenKind::Backslash),
                    b'@' => Ok(TokenKind::At),
                    b'(' => Ok(TokenKind::LParen),
                    b')' => Ok(TokenKind::RParen),
                    b'[' => Ok(TokenKind::LBracket),
                    b']' => Ok(TokenKind::RBracket),
                    b'{' => Ok(TokenKind::LBrace),
                    b'}' => Ok(TokenKind::RBrace),
                    other => Err(self.err(format!("unexpected character '{}'", other as char))),
                }
            }
        }
    }

    fn lex_single_string(&mut self) -> Result<TokenKind> {
        let start = self.pos;
        self.pos += 1; // opening `'`
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'\\' {
                self.pos += 2;
                continue;
            }
            if b == b'\n' {
                self.line += 1;
            }
            if b == b'\'' {
                self.pos += 1;
                return Ok(TokenKind::StringLit(self.src[start..self.pos].to_string()));
            }
            self.pos += 1;
        }
        Err(self.err("unterminated single-quoted string"))
    }

    fn lex_double_string(&mut self) -> Result<TokenKind> {
        let start = self.pos;
        self.pos += 1; // opening `"`
        let mut parts: Vec<InterpPart> = Vec::new();
        let mut has_interp = false;
        let mut lit_buf = String::new();

        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'\\' {
                if self.pos + 1 < self.bytes.len() {
                    let next = self.bytes[self.pos + 1];
                    if next == b'\n' {
                        self.line += 1;
                    }
                    lit_buf.push('\\');
                    lit_buf.push(next as char);
                    self.pos += 2;
                    continue;
                }
                return Err(self.err("unterminated escape sequence in string"));
            }
            if b == b'#' && self.peek_at(1) == Some(b'{') {
                has_interp = true;
                if !lit_buf.is_empty() {
                    parts.push(InterpPart::Literal(std::mem::take(&mut lit_buf)));
                }
                self.pos += 2; // skip `#{`
                let expr_start = self.pos;
                let mut depth = 1usize;
                while self.pos < self.bytes.len() && depth > 0 {
                    let c = self.bytes[self.pos];
                    if c == b'"' || c == b'\'' {
                        let q = c;
                        self.pos += 1;
                        while self.pos < self.bytes.len() {
                            if self.bytes[self.pos] == b'\\' {
                                self.pos += 2;
                                continue;
                            }
                            if self.bytes[self.pos] == q {
                                self.pos += 1;
                                break;
                            }
                            self.pos += 1;
                        }
                        continue;
                    }
                    if c == b'{' {
                        depth += 1;
                    } else if c == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            let expr_src = self.src[expr_start..self.pos].to_string();
                            parts.push(InterpPart::Expr(expr_src));
                            self.pos += 1; // skip closing `}`
                            break;
                        }
                    } else if c == b'\n' {
                        self.line += 1;
                    }
                    self.pos += 1;
                }
                if depth != 0 {
                    return Err(self.err("unterminated string interpolation #{...}"));
                }
                continue;
            }
            if b == b'"' {
                self.pos += 1;
                if !has_interp {
                    return Ok(TokenKind::StringLit(self.src[start..self.pos].to_string()));
                }
                if !lit_buf.is_empty() {
                    parts.push(InterpPart::Literal(lit_buf));
                }
                return Ok(TokenKind::InterpString(parts));
            }
            if b == b'\n' {
                self.line += 1;
            }
            // Copy full UTF-8 character safely
            let ch = self.src[self.pos..].chars().next().unwrap();
            lit_buf.push(ch);
            self.pos += ch.len_utf8();
        }
        Err(self.err("unterminated double-quoted string"))
    }

    fn lex_number(&mut self) -> TokenKind {
        let start = self.pos;
        if self.bytes[self.pos] == b'0'
            && matches!(self.peek_at(1), Some(b'x') | Some(b'X'))
        {
            self.pos += 2;
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_hexdigit() || c == b'.' || c == b'_')
            {
                self.pos += 1;
            }
            if matches!(self.peek(), Some(b'p') | Some(b'P')) {
                self.pos += 1;
                if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                    self.pos += 1;
                }
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            return TokenKind::Number(self.src[start..self.pos].replace('_', ""));
        }

        while self.peek().is_some_and(|c| c.is_ascii_digit() || c == b'_') {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') && self.peek_at(1) != Some(b'.') {
            self.pos += 1;
            while self.peek().is_some_and(|c| c.is_ascii_digit() || c == b'_') {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        TokenKind::Number(self.src[start..self.pos].replace('_', ""))
    }

    fn lex_ident_or_keyword(&mut self) -> TokenKind {
        let start = self.pos;
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            self.pos += 1;
        }
        let word = &self.src[start..self.pos];
        if word == "or" && self.peek() == Some(b'=') && self.peek_at(1) != Some(b'=') {
            self.pos += 1;
            return TokenKind::OrEq;
        }
        if word == "and" && self.peek() == Some(b'=') && self.peek_at(1) != Some(b'=') {
            self.pos += 1;
            return TokenKind::AndEq;
        }
        match word {
            "and" => TokenKind::And,
            "as" => TokenKind::As,
            "break" => TokenKind::Break,
            "class" => TokenKind::Class,
            "continue" => TokenKind::Continue,
            "do" => TokenKind::Do,
            "else" => TokenKind::Else,
            "elseif" => TokenKind::Elseif,
            "export" => TokenKind::Export,
            "extends" => TokenKind::Extends,
            "false" => TokenKind::False,
            "for" => TokenKind::For,
            "from" => TokenKind::From,
            "if" => TokenKind::If,
            "import" => TokenKind::Import,
            "in" => TokenKind::In,
            "local" => TokenKind::Local,
            "nil" => TokenKind::Nil,
            "not" => TokenKind::Not,
            "or" => TokenKind::Or,
            "return" => TokenKind::Return,
            "then" => TokenKind::Then,
            "true" => TokenKind::True,
            "unless" => TokenKind::Unless,
            "when" => TokenKind::When,
            "while" => TokenKind::While,
            _ => TokenKind::Ident(word.to_string()),
        }
    }
}

// ============================================================================
// AST
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssignOp {
    Eq,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Concat,
    Or,
    And,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnaryOp {
    Not,
    Neg,
    Len,
    BitNot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinaryOp {
    Or,
    And,
    Lt,
    Gt,
    Le,
    Ge,
    NotEq,
    Eq,
    BitOr,
    BitXor,
    BitAnd,
    Shl,
    Shr,
    Concat,
    Add,
    Sub,
    Mul,
    Div,
    FloorDiv,
    Mod,
    Pow,
}

impl BinaryOp {
    fn precedence(self) -> u8 {
        match self {
            BinaryOp::Or => 1,
            BinaryOp::And => 2,
            BinaryOp::Lt
            | BinaryOp::Gt
            | BinaryOp::Le
            | BinaryOp::Ge
            | BinaryOp::NotEq
            | BinaryOp::Eq => 3,
            BinaryOp::BitOr => 4,
            BinaryOp::BitXor => 5,
            BinaryOp::BitAnd => 6,
            BinaryOp::Shl | BinaryOp::Shr => 7,
            BinaryOp::Concat => 8,
            BinaryOp::Add | BinaryOp::Sub => 9,
            BinaryOp::Mul | BinaryOp::Div | BinaryOp::FloorDiv | BinaryOp::Mod => 10,
            BinaryOp::Pow => 12,
        }
    }

    fn is_right_assoc(self) -> bool {
        matches!(self, BinaryOp::Concat | BinaryOp::Pow)
    }

    fn lua_str(self) -> &'static str {
        match self {
            BinaryOp::Or => "or",
            BinaryOp::And => "and",
            BinaryOp::Lt => "<",
            BinaryOp::Gt => ">",
            BinaryOp::Le => "<=",
            BinaryOp::Ge => ">=",
            BinaryOp::NotEq => "~=",
            BinaryOp::Eq => "==",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "~",
            BinaryOp::BitAnd => "&",
            BinaryOp::Shl => "<<",
            BinaryOp::Shr => ">>",
            BinaryOp::Concat => "..",
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::FloorDiv => "//",
            BinaryOp::Mod => "%",
            BinaryOp::Pow => "^",
        }
    }
}

#[derive(Debug, Clone)]
struct Param {
    name: String,
    default: Option<Expr>,
    assign_self: bool,
}

#[derive(Debug, Clone)]
enum TableEntry {
    Array(Expr),
    KeyVal(String, Expr),
    ComputedKeyVal(Expr, Expr),
}

#[derive(Debug, Clone)]
enum CompClause {
    ForList {
        var: String,
        list: Expr,
    },
    ForGeneric {
        vars: Vec<String>,
        iter: Vec<Expr>,
    },
    ForNumeric {
        var: String,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
    },
    When(Expr),
}

#[derive(Debug, Clone)]
enum Expr {
    Nil,
    Bool(bool),
    Number(String),
    StringLit(String),
    Vararg,
    SelfRef,
    SelfClass,
    Ident(String),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    MethodCall {
        object: Box<Expr>,
        method: String,
        args: Vec<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Paren(Box<Expr>),
    Table(Vec<TableEntry>),
    Func {
        params: Vec<Param>,
        fat_arrow: bool,
        body: Vec<Stmt>,
    },
    IfExpr {
        negated: bool,
        cond: Box<Expr>,
        then_block: Vec<Stmt>,
        elseifs: Vec<(Expr, Vec<Stmt>)>,
        else_block: Option<Vec<Stmt>>,
    },
    ListComp {
        value: Box<Expr>,
        clauses: Vec<CompClause>,
    },
    TableComp {
        key: Box<Expr>,
        value: Box<Expr>,
        clauses: Vec<CompClause>,
    },
}

#[derive(Debug, Clone)]
enum ExportStmt {
    All,
    Proper,
    Names(Vec<String>),
    Assign {
        names: Vec<String>,
        values: Vec<Expr>,
    },
}

#[derive(Debug, Clone)]
enum ClassItem {
    Method { name: String, value: Expr },
    ClassProp { name: String, value: Expr },
    Stmt(Stmt),
}

#[derive(Debug, Clone)]
enum Stmt {
    Export(ExportStmt),
    Local {
        names: Vec<String>,
        values: Option<Vec<Expr>>,
    },
    Import {
        names: Vec<(String, String)>,
        from: Expr,
    },
    Assign {
        targets: Vec<Expr>,
        op: AssignOp,
        values: Vec<Expr>,
    },
    Return(Vec<Expr>),
    Break,
    Continue,
    If {
        negated: bool,
        cond: Expr,
        then_block: Vec<Stmt>,
        elseifs: Vec<(Expr, Vec<Stmt>)>,
        else_block: Option<Vec<Stmt>>,
    },
    While {
        negated: bool,
        cond: Expr,
        body: Vec<Stmt>,
    },
    ForNumeric {
        var: String,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
        body: Vec<Stmt>,
    },
    ForGeneric {
        vars: Vec<String>,
        iter: Vec<Expr>,
        body: Vec<Stmt>,
    },
    ForList {
        var: String,
        list: Expr,
        body: Vec<Stmt>,
    },
    Do(Vec<Stmt>),
    Class {
        name: Option<String>,
        exported: bool,
        parent: Option<Expr>,
        items: Vec<ClassItem>,
    },
    ExprStmt(Expr),
}

// ============================================================================
// Parser
// ============================================================================

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn cur(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn peek(&self, offset: usize) -> &Token {
        &self.tokens[(self.pos + offset).min(self.tokens.len() - 1)]
    }

    fn bump(&mut self) -> Token {
        let tok = self.cur().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        tok
    }

    fn err(&self, msg: impl Into<String>) -> AutomationError {
        AutomationError::ScriptLoad(format!(
            "MoonScript parse error at line {}: {}",
            self.cur().line,
            msg.into()
        ))
    }

    fn expect(&mut self, expected: TokenKind) -> Result<Token> {
        if self.cur().kind == expected {
            Ok(self.bump())
        } else {
            Err(self.err(format!(
                "expected {:?}, found {:?}",
                expected,
                self.cur().kind
            )))
        }
    }

    fn expect_ident(&mut self) -> Result<String> {
        match &self.cur().kind {
            TokenKind::Ident(s) => {
                let name = s.clone();
                self.bump();
                Ok(name)
            }
            other => Err(self.err(format!("expected identifier, found {other:?}"))),
        }
    }

    fn expect_field_name(&mut self) -> Result<String> {
        // Lua/MoonScript allows keywords or identifiers as table/field keys in some contexts
        let s = match &self.cur().kind {
            TokenKind::Ident(name) => name.clone(),
            TokenKind::And => "and".into(),
            TokenKind::Break => "break".into(),
            TokenKind::Class => "class".into(),
            TokenKind::Continue => "continue".into(),
            TokenKind::Do => "do".into(),
            TokenKind::Else => "else".into(),
            TokenKind::Elseif => "elseif".into(),
            TokenKind::Export => "export".into(),
            TokenKind::Extends => "extends".into(),
            TokenKind::False => "false".into(),
            TokenKind::For => "for".into(),
            TokenKind::From => "from".into(),
            TokenKind::If => "if".into(),
            TokenKind::Import => "import".into(),
            TokenKind::In => "in".into(),
            TokenKind::Local => "local".into(),
            TokenKind::Nil => "nil".into(),
            TokenKind::Not => "not".into(),
            TokenKind::Or => "or".into(),
            TokenKind::Return => "return".into(),
            TokenKind::Then => "then".into(),
            TokenKind::True => "true".into(),
            TokenKind::Unless => "unless".into(),
            TokenKind::When => "when".into(),
            TokenKind::While => "while".into(),
            TokenKind::As => "as".into(),
            other => return Err(self.err(format!("expected field name, found {other:?}"))),
        };
        self.bump();
        Ok(s)
    }

    fn skip_separators(&mut self) {
        while matches!(self.cur().kind, TokenKind::Newline | TokenKind::Semi) {
            self.bump();
        }
    }

    fn parse_program(&mut self) -> Result<Vec<Stmt>> {
        let mut stmts = Vec::new();
        self.skip_separators();
        while !matches!(self.cur().kind, TokenKind::Eof) {
            if matches!(self.cur().kind, TokenKind::Dedent) {
                self.bump();
                self.skip_separators();
                continue;
            }
            stmts.push(self.parse_stmt()?);
            self.skip_separators();
        }
        Ok(stmts)
    }

    fn parse_indented_block(&mut self) -> Result<Vec<Stmt>> {
        self.expect(TokenKind::Indent)?;
        let mut stmts = Vec::new();
        self.skip_separators();
        while !matches!(self.cur().kind, TokenKind::Dedent | TokenKind::Eof) {
            stmts.push(self.parse_stmt()?);
            self.skip_separators();
        }
        if matches!(self.cur().kind, TokenKind::Dedent) {
            self.bump();
        }
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt> {
        let stmt = match self.cur().kind {
            TokenKind::Export => self.parse_export()?,
            TokenKind::Local => self.parse_local()?,
            TokenKind::Import => self.parse_import()?,
            TokenKind::Return => self.parse_return()?,
            TokenKind::Break => {
                self.bump();
                Stmt::Break
            }
            TokenKind::Continue => {
                self.bump();
                Stmt::Continue
            }
            TokenKind::If => self.parse_if_stmt(false)?,
            TokenKind::Unless => self.parse_if_stmt(true)?,
            TokenKind::While => self.parse_while_stmt()?,
            TokenKind::For => self.parse_for_stmt()?,
            TokenKind::Do => {
                self.bump();
                let body = if matches!(self.cur().kind, TokenKind::Indent) {
                    self.parse_indented_block()?
                } else {
                    vec![self.parse_stmt()?]
                };
                Stmt::Do(body)
            }
            TokenKind::Class => self.parse_class_stmt(false)?,
            _ => self.parse_assign_or_expr_stmt()?,
        };

        // Postfix conditional on the same line: `stmt if cond` / `stmt unless cond`
        if matches!(self.cur().kind, TokenKind::If | TokenKind::Unless) {
            let negated = matches!(self.cur().kind, TokenKind::Unless);
            self.bump();
            let cond = self.parse_expr(true)?;
            return Ok(Stmt::If {
                negated,
                cond,
                then_block: vec![stmt],
                elseifs: Vec::new(),
                else_block: None,
            });
        }

        Ok(stmt)
    }

    fn parse_export(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::Export)?;
        match self.cur().kind {
            TokenKind::Star => {
                self.bump();
                Ok(Stmt::Export(ExportStmt::All))
            }
            TokenKind::Caret => {
                self.bump();
                Ok(Stmt::Export(ExportStmt::Proper))
            }
            TokenKind::Class => self.parse_class_stmt(true),
            _ => {
                let mut names = vec![self.expect_ident()?];
                while matches!(self.cur().kind, TokenKind::Comma) {
                    self.bump();
                    names.push(self.expect_ident()?);
                }
                if matches!(self.cur().kind, TokenKind::Eq) {
                    self.bump();
                    let values = self.parse_rhs_list(names.len() == 1)?;
                    Ok(Stmt::Export(ExportStmt::Assign { names, values }))
                } else {
                    Ok(Stmt::Export(ExportStmt::Names(names)))
                }
            }
        }
    }

    fn parse_local(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::Local)?;
        let mut names = vec![self.expect_ident()?];
        while matches!(self.cur().kind, TokenKind::Comma) {
            self.bump();
            names.push(self.expect_ident()?);
        }
        let values = if matches!(self.cur().kind, TokenKind::Eq) {
            self.bump();
            Some(self.parse_rhs_list(names.len() == 1)?)
        } else {
            None
        };
        Ok(Stmt::Local { names, values })
    }

    fn parse_import(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::Import)?;
        let mut names = Vec::new();
        loop {
            let orig = self.expect_ident()?;
            let alias = if matches!(self.cur().kind, TokenKind::As) {
                self.bump();
                self.expect_ident()?
            } else {
                orig.clone()
            };
            names.push((orig, alias));
            if matches!(self.cur().kind, TokenKind::Comma) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(TokenKind::From)?;
        let from = self.parse_expr(false)?;
        Ok(Stmt::Import { names, from })
    }

    fn parse_return(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::Return)?;
        let is_postfix_if = matches!(self.cur().kind, TokenKind::If | TokenKind::Unless) && {
            // Distinguish bare `return if cond` (postfix) from `return if cond then a else b`
            // or multi-line `return if cond\n  a`: scan ahead to the end of the line.
            let mut look = 1usize;
            let mut is_if_expr = false;
            loop {
                match self.peek(look).kind {
                    TokenKind::Then => {
                        is_if_expr = true;
                        break;
                    }
                    TokenKind::Indent => {
                        is_if_expr = true;
                        break;
                    }
                    TokenKind::Newline | TokenKind::Dedent | TokenKind::Semi | TokenKind::Eof => {
                        break;
                    }
                    _ => look += 1,
                }
            }
            !is_if_expr
        };
        if is_postfix_if
            || matches!(
                self.cur().kind,
                TokenKind::Newline | TokenKind::Dedent | TokenKind::Semi | TokenKind::Eof
            )
        {
            return Ok(Stmt::Return(Vec::new()));
        }
        let first = self.parse_expr(true)?;
        let mut vals = vec![first];
        while matches!(self.cur().kind, TokenKind::Comma) {
            self.bump();
            vals.push(self.parse_expr(false)?);
        }
        Ok(Stmt::Return(vals))
    }

    fn parse_if_parts(
        &mut self,
        negated: bool,
    ) -> Result<(bool, Expr, Vec<Stmt>, Vec<(Expr, Vec<Stmt>)>, Option<Vec<Stmt>>)> {
        self.bump(); // consume `if` or `unless`
        let cond = self.parse_expr(false)?;
        let then_block = self.parse_branch_body()?;

        let mut elseifs = Vec::new();
        let mut else_block = None;

        loop {
            let next_is_elseif = match self.cur().kind {
                TokenKind::Elseif => true,
                TokenKind::Newline if matches!(self.peek(1).kind, TokenKind::Elseif) => {
                    self.bump();
                    true
                }
                _ => false,
            };
            if next_is_elseif {
                self.bump(); // consume `elseif`
                let ec = self.parse_expr(false)?;
                let eb = self.parse_branch_body()?;
                elseifs.push((ec, eb));
                continue;
            }

            let next_is_else = match self.cur().kind {
                TokenKind::Else => true,
                TokenKind::Newline if matches!(self.peek(1).kind, TokenKind::Else) => {
                    self.bump();
                    true
                }
                _ => false,
            };
            if next_is_else {
                self.bump(); // consume `else`
                else_block = Some(if matches!(self.cur().kind, TokenKind::Indent) {
                    self.parse_indented_block()?
                } else {
                    vec![self.parse_inline_branch_stmt()?]
                });
            }
            break;
        }

        Ok((negated, cond, then_block, elseifs, else_block))
    }

    fn parse_branch_body(&mut self) -> Result<Vec<Stmt>> {
        if matches!(self.cur().kind, TokenKind::Then) {
            self.bump();
            if matches!(self.cur().kind, TokenKind::Indent) {
                self.parse_indented_block()
            } else {
                Ok(vec![self.parse_inline_branch_stmt()?])
            }
        } else if matches!(self.cur().kind, TokenKind::Indent) {
            self.parse_indented_block()
        } else {
            Err(self.err("expected indented block or 'then' after condition"))
        }
    }

    fn parse_inline_branch_stmt(&mut self) -> Result<Stmt> {
        match self.cur().kind {
            TokenKind::Return => self.parse_return(),
            TokenKind::Break => {
                self.bump();
                Ok(Stmt::Break)
            }
            TokenKind::Continue => {
                self.bump();
                Ok(Stmt::Continue)
            }
            _ => self.parse_assign_or_expr_stmt(),
        }
    }

    fn parse_if_stmt(&mut self, negated: bool) -> Result<Stmt> {
        let (negated, cond, then_block, elseifs, else_block) = self.parse_if_parts(negated)?;
        Ok(Stmt::If {
            negated,
            cond,
            then_block,
            elseifs,
            else_block,
        })
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::While)?;
        let cond = self.parse_expr(false)?;
        let body = if matches!(self.cur().kind, TokenKind::Do) {
            self.bump();
            if matches!(self.cur().kind, TokenKind::Indent) {
                self.parse_indented_block()?
            } else {
                vec![self.parse_inline_branch_stmt()?]
            }
        } else {
            self.parse_indented_block()?
        };
        Ok(Stmt::While {
            negated: false,
            cond,
            body,
        })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt> {
        self.expect(TokenKind::For)?;
        let first_var = self.expect_ident()?;

        if matches!(self.cur().kind, TokenKind::Eq) {
            self.bump();
            let start = self.parse_expr(false)?;
            self.expect(TokenKind::Comma)?;
            let end = self.parse_expr(false)?;
            let step = if matches!(self.cur().kind, TokenKind::Comma) {
                self.bump();
                Some(self.parse_expr(false)?)
            } else {
                None
            };
            let body = self.parse_loop_body()?;
            return Ok(Stmt::ForNumeric {
                var: first_var,
                start,
                end,
                step,
                body,
            });
        }

        let mut vars = vec![first_var];
        while matches!(self.cur().kind, TokenKind::Comma) {
            self.bump();
            vars.push(self.expect_ident()?);
        }
        self.expect(TokenKind::In)?;

        if matches!(self.cur().kind, TokenKind::Star) {
            self.bump();
            let list = self.parse_expr(false)?;
            let body = self.parse_loop_body()?;
            return Ok(Stmt::ForList {
                var: vars.into_iter().next().unwrap(),
                list,
                body,
            });
        }

        let mut iter = vec![self.parse_expr(false)?];
        while matches!(self.cur().kind, TokenKind::Comma) {
            self.bump();
            iter.push(self.parse_expr(false)?);
        }
        let body = self.parse_loop_body()?;
        Ok(Stmt::ForGeneric { vars, iter, body })
    }

    fn parse_loop_body(&mut self) -> Result<Vec<Stmt>> {
        if matches!(self.cur().kind, TokenKind::Do) {
            self.bump();
            if matches!(self.cur().kind, TokenKind::Indent) {
                self.parse_indented_block()
            } else {
                Ok(vec![self.parse_inline_branch_stmt()?])
            }
        } else {
            self.parse_indented_block()
        }
    }

    fn parse_class_stmt(&mut self, exported: bool) -> Result<Stmt> {
        self.expect(TokenKind::Class)?;
        let name = if matches!(self.cur().kind, TokenKind::Ident(_)) {
            Some(self.expect_ident()?)
        } else {
            None
        };
        let parent = if matches!(self.cur().kind, TokenKind::Extends) {
            self.bump();
            Some(self.parse_expr(false)?)
        } else {
            None
        };
        let mut items = Vec::new();
        if matches!(self.cur().kind, TokenKind::Indent) {
            self.bump();
            self.skip_separators();
            while !matches!(self.cur().kind, TokenKind::Dedent | TokenKind::Eof) {
                if matches!(self.cur().kind, TokenKind::At)
                    && matches!(self.peek(2).kind, TokenKind::Colon)
                {
                    self.bump(); // `@`
                    let prop = self.expect_field_name()?;
                    self.expect(TokenKind::Colon)?;
                    let val = self.parse_expr(true)?;
                    items.push(ClassItem::ClassProp {
                        name: prop,
                        value: val,
                    });
                } else if matches!(self.peek(1).kind, TokenKind::Colon) {
                    let mname = self.expect_field_name()?;
                    self.expect(TokenKind::Colon)?;
                    let val = self.parse_expr(true)?;
                    items.push(ClassItem::Method {
                        name: mname,
                        value: val,
                    });
                } else {
                    items.push(ClassItem::Stmt(self.parse_stmt()?));
                }
                self.skip_separators();
            }
            if matches!(self.cur().kind, TokenKind::Dedent) {
                self.bump();
            }
        }
        Ok(Stmt::Class {
            name,
            exported,
            parent,
            items,
        })
    }

    fn parse_assign_or_expr_stmt(&mut self) -> Result<Stmt> {
        let first = self.parse_expr(true)?;

        // Check for multi-target assignment `a, b = ...`
        if matches!(self.cur().kind, TokenKind::Comma) {
            let mut targets = vec![first];
            while matches!(self.cur().kind, TokenKind::Comma) {
                self.bump();
                targets.push(self.parse_expr(false)?);
            }
            self.expect(TokenKind::Eq)?;
            let values = self.parse_rhs_list(false)?;
            return Ok(Stmt::Assign {
                targets,
                op: AssignOp::Eq,
                values,
            });
        }

        // Check for single-target assignment or compound assignment
        if let Some(op) = self.take_assign_op() {
            let values = self.parse_rhs_list(true)?;
            return Ok(Stmt::Assign {
                targets: vec![first],
                op,
                values,
            });
        }

        Ok(Stmt::ExprStmt(first))
    }

    fn parse_rhs_list(&mut self, single_target: bool) -> Result<Vec<Expr>> {
        let first = self.parse_expr(single_target)?;
        let mut vals = vec![first];
        while matches!(self.cur().kind, TokenKind::Comma) {
            self.bump();
            vals.push(self.parse_expr(false)?);
        }
        Ok(vals)
    }

    fn take_assign_op(&mut self) -> Option<AssignOp> {
        let op = match self.cur().kind {
            TokenKind::Eq => AssignOp::Eq,
            TokenKind::PlusEq => AssignOp::Add,
            TokenKind::MinusEq => AssignOp::Sub,
            TokenKind::StarEq => AssignOp::Mul,
            TokenKind::SlashEq => AssignOp::Div,
            TokenKind::PercentEq => AssignOp::Mod,
            TokenKind::ConcatEq => AssignOp::Concat,
            TokenKind::OrEq => AssignOp::Or,
            TokenKind::AndEq => AssignOp::And,
            _ => return None,
        };
        self.bump();
        Some(op)
    }

    // ------------------------------------------------------------------------
    // Expressions
    // ------------------------------------------------------------------------

    fn parse_expr(&mut self, allow_comma_args: bool) -> Result<Expr> {
        self.parse_binary(1, allow_comma_args)
    }

    fn peek_binary_op(&self) -> Option<BinaryOp> {
        match self.cur().kind {
            TokenKind::Or => Some(BinaryOp::Or),
            TokenKind::And => Some(BinaryOp::And),
            TokenKind::Lt => Some(BinaryOp::Lt),
            TokenKind::Gt => Some(BinaryOp::Gt),
            TokenKind::Le => Some(BinaryOp::Le),
            TokenKind::Ge => Some(BinaryOp::Ge),
            TokenKind::NotEq => Some(BinaryOp::NotEq),
            TokenKind::EqEq => Some(BinaryOp::Eq),
            TokenKind::Pipe => Some(BinaryOp::BitOr),
            TokenKind::Tilde => Some(BinaryOp::BitXor),
            TokenKind::Amp => Some(BinaryOp::BitAnd),
            TokenKind::Shl => Some(BinaryOp::Shl),
            TokenKind::Shr => Some(BinaryOp::Shr),
            TokenKind::Concat => Some(BinaryOp::Concat),
            TokenKind::Plus => Some(BinaryOp::Add),
            TokenKind::Minus => Some(BinaryOp::Sub),
            TokenKind::Star => Some(BinaryOp::Mul),
            TokenKind::Slash => Some(BinaryOp::Div),
            TokenKind::FloorDiv => Some(BinaryOp::FloorDiv),
            TokenKind::Percent => Some(BinaryOp::Mod),
            TokenKind::Caret => Some(BinaryOp::Pow),
            _ => None,
        }
    }

    fn parse_binary(&mut self, min_prec: u8, allow_comma_args: bool) -> Result<Expr> {
        let mut left = self.parse_unary(allow_comma_args)?;
        while let Some(op) = self.peek_binary_op() {
            let prec = op.precedence();
            if prec < min_prec {
                break;
            }
            self.bump();
            let next_min = if op.is_right_assoc() { prec } else { prec + 1 };
            let right = self.parse_binary(next_min, allow_comma_args)?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self, allow_comma_args: bool) -> Result<Expr> {
        let op = match self.cur().kind {
            TokenKind::Not => Some(UnaryOp::Not),
            TokenKind::Minus => Some(UnaryOp::Neg),
            TokenKind::Hash => Some(UnaryOp::Len),
            TokenKind::Tilde => Some(UnaryOp::BitNot),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            // Unary binds tighter than everything except `^` (prec 12)
            let expr = self.parse_binary(11, allow_comma_args)?;
            return Ok(Expr::Unary {
                op,
                expr: Box::new(expr),
            });
        }
        self.parse_postfix(allow_comma_args)
    }

    fn is_callable(expr: &Expr) -> bool {
        matches!(
            expr,
            Expr::Ident(_)
                | Expr::Field(_, _)
                | Expr::Index(_, _)
                | Expr::Call { .. }
                | Expr::MethodCall { .. }
                | Expr::Paren(_)
                | Expr::SelfRef
                | Expr::SelfClass
        )
    }

    fn can_start_unparen_arg(&self) -> bool {
        let tok = self.cur();
        if !tok.space_before {
            return false;
        }
        match tok.kind {
            TokenKind::Ident(_)
            | TokenKind::Number(_)
            | TokenKind::StringLit(_)
            | TokenKind::InterpString(_)
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Nil
            | TokenKind::Vararg
            | TokenKind::At
            | TokenKind::AtAt
            | TokenKind::LParen
            | TokenKind::LBracket
            | TokenKind::LBrace
            | TokenKind::Hash
            | TokenKind::Not
            | TokenKind::Tilde
            | TokenKind::Arrow
            | TokenKind::FatArrow => true,
            // `f -1` (unary minus attached to operand) is a call arg; `a - b` is subtraction
            TokenKind::Minus => !self.peek(1).space_before,
            _ => false,
        }
    }

    fn parse_postfix(&mut self, allow_comma_args: bool) -> Result<Expr> {
        let mut expr = self.parse_primary()?;

        loop {
            match &self.cur().kind {
                // Field access `a.b`
                TokenKind::Dot => {
                    self.bump();
                    let field = self.expect_field_name()?;
                    expr = Expr::Field(Box::new(expr), field);
                }
                // Indexing `a[b]` (must have NO space before `[`, otherwise it's an unparen call arg!)
                TokenKind::LBracket if !self.cur().space_before => {
                    self.bump();
                    let idx = self.parse_expr(false)?;
                    self.expect(TokenKind::RBracket)?;
                    expr = Expr::Index(Box::new(expr), Box::new(idx));
                }
                // Tight parenthesized call `f(a, b)`
                TokenKind::LParen if !self.cur().space_before && Self::is_callable(&expr) => {
                    let args = self.parse_paren_args()?;
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args,
                    };
                }
                // Tight zero-arg call `f!`
                TokenKind::Bang if !self.cur().space_before && Self::is_callable(&expr) => {
                    self.bump();
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args: Vec::new(),
                    };
                }
                // Tight string call `tr"Select overlaps"` or table call `f{a: 1}`
                TokenKind::StringLit(_) | TokenKind::InterpString(_) | TokenKind::LBrace
                    if !self.cur().space_before && Self::is_callable(&expr) =>
                {
                    let arg = self.parse_primary()?;
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args: vec![arg],
                    };
                }
                // Method call `obj\method(args)` / `obj\method args` / `obj\method!`
                TokenKind::Backslash => {
                    self.bump();
                    let method = self.expect_field_name()?;
                    let args = if matches!(self.cur().kind, TokenKind::LParen)
                        && !self.cur().space_before
                    {
                        self.parse_paren_args()?
                    } else if matches!(self.cur().kind, TokenKind::Bang)
                        && !self.cur().space_before
                    {
                        self.bump();
                        Vec::new()
                    } else if matches!(
                        self.cur().kind,
                        TokenKind::StringLit(_) | TokenKind::InterpString(_) | TokenKind::LBrace
                    ) && !self.cur().space_before
                    {
                        vec![self.parse_primary()?]
                    } else if self.can_start_unparen_arg() {
                        self.parse_unparen_args(allow_comma_args)?
                    } else {
                        Vec::new()
                    };
                    expr = Expr::MethodCall {
                        object: Box::new(expr),
                        method,
                        args,
                    };
                }
                // Spaced unparenthesized call `f a, b`
                _ if Self::is_callable(&expr) && self.can_start_unparen_arg() => {
                    let args = self.parse_unparen_args(allow_comma_args)?;
                    expr = Expr::Call {
                        callee: Box::new(expr),
                        args,
                    };
                    // An unparenthesized call consumes to the end of its argument list
                    break;
                }
                _ => break,
            }
        }

        Ok(expr)
    }

    fn parse_paren_args(&mut self) -> Result<Vec<Expr>> {
        self.expect(TokenKind::LParen)?;
        let mut args = Vec::new();
        self.skip_delims_ws();
        if !matches!(self.cur().kind, TokenKind::RParen) {
            loop {
                args.push(self.parse_expr(false)?);
                self.skip_delims_ws();
                if matches!(self.cur().kind, TokenKind::Comma) {
                    self.bump();
                    self.skip_delims_ws();
                    if matches!(self.cur().kind, TokenKind::RParen) {
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.expect(TokenKind::RParen)?;
        Ok(args)
    }

    fn parse_unparen_args(&mut self, allow_comma_args: bool) -> Result<Vec<Expr>> {
        let first = self.parse_expr(false)?;
        let mut args = vec![first];
        if allow_comma_args {
            while matches!(self.cur().kind, TokenKind::Comma) {
                self.bump();
                args.push(self.parse_expr(false)?);
            }
        }
        Ok(args)
    }

    fn skip_delims_ws(&mut self) {
        while matches!(
            self.cur().kind,
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
        ) {
            self.bump();
        }
    }

    fn parse_primary(&mut self) -> Result<Expr> {
        match self.cur().kind.clone() {
            TokenKind::Nil => {
                self.bump();
                Ok(Expr::Nil)
            }
            TokenKind::True => {
                self.bump();
                Ok(Expr::Bool(true))
            }
            TokenKind::False => {
                self.bump();
                Ok(Expr::Bool(false))
            }
            TokenKind::Number(n) => {
                self.bump();
                Ok(Expr::Number(n))
            }
            TokenKind::StringLit(s) => {
                self.bump();
                Ok(Expr::StringLit(s))
            }
            TokenKind::InterpString(parts) => {
                self.bump();
                self.build_interp_expr(parts)
            }
            TokenKind::Vararg => {
                self.bump();
                Ok(Expr::Vararg)
            }
            TokenKind::Ident(name) => {
                self.bump();
                Ok(Expr::Ident(name))
            }
            TokenKind::At => {
                self.bump();
                if !self.cur().space_before && matches!(self.cur().kind, TokenKind::Ident(_)) {
                    let field = self.expect_ident()?;
                    Ok(Expr::Field(Box::new(Expr::SelfRef), field))
                } else {
                    Ok(Expr::SelfRef)
                }
            }
            TokenKind::AtAt => {
                self.bump();
                if !self.cur().space_before && matches!(self.cur().kind, TokenKind::Ident(_)) {
                    let field = self.expect_ident()?;
                    Ok(Expr::Field(Box::new(Expr::SelfClass), field))
                } else {
                    Ok(Expr::SelfClass)
                }
            }
            // Parameterless arrow function `-> ...` or `=> ...`
            TokenKind::Arrow | TokenKind::FatArrow => {
                let fat_arrow = matches!(self.cur().kind, TokenKind::FatArrow);
                self.bump();
                let body = self.parse_func_body()?;
                Ok(Expr::Func {
                    params: Vec::new(),
                    fat_arrow,
                    body,
                })
            }
            // Either arrow function `(a, b) -> ...` OR parenthesized expression `(expr)`
            TokenKind::LParen => {
                if let Some(func_expr) = self.try_parse_arrow_func()? {
                    return Ok(func_expr);
                }
                self.expect(TokenKind::LParen)?;
                self.skip_delims_ws();
                let inner = self.parse_expr(false)?;
                self.skip_delims_ws();
                self.expect(TokenKind::RParen)?;
                Ok(Expr::Paren(Box::new(inner)))
            }
            // List comprehension `[expr for ... when ...]`
            TokenKind::LBracket => self.parse_list_comprehension(),
            // Table literal `{...}` or table comprehension `{k, v for ...}`
            TokenKind::LBrace => self.parse_table_or_comp(),
            // `if` / `unless` expression
            TokenKind::If => {
                let (negated, cond, then_block, elseifs, else_block) =
                    self.parse_if_parts(false)?;
                Ok(Expr::IfExpr {
                    negated,
                    cond: Box::new(cond),
                    then_block,
                    elseifs,
                    else_block,
                })
            }
            TokenKind::Unless => {
                let (negated, cond, then_block, elseifs, else_block) =
                    self.parse_if_parts(true)?;
                Ok(Expr::IfExpr {
                    negated,
                    cond: Box::new(cond),
                    then_block,
                    elseifs,
                    else_block,
                })
            }
            other => Err(self.err(format!("unexpected token in expression: {other:?}"))),
        }
    }

    fn build_interp_expr(&self, parts: Vec<InterpPart>) -> Result<Expr> {
        if parts.is_empty() {
            return Ok(Expr::StringLit("\"\"".to_string()));
        }
        let mut exprs = Vec::with_capacity(parts.len());
        for part in parts {
            match part {
                InterpPart::Literal(lit) => {
                    exprs.push(Expr::StringLit(format!("\"{lit}\"")));
                }
                InterpPart::Expr(src) => {
                    let toks = Lexer::new(&src).tokenize()?;
                    let mut sub = Parser::new(toks);
                    let e = sub.parse_expr(true)?;
                    exprs.push(Expr::Call {
                        callee: Box::new(Expr::Ident("tostring".to_string())),
                        args: vec![e],
                    });
                }
            }
        }
        let mut iter = exprs.into_iter();
        let mut acc = iter.next().unwrap();
        for next in iter {
            acc = Expr::Binary {
                op: BinaryOp::Concat,
                left: Box::new(acc),
                right: Box::new(next),
            };
        }
        Ok(Expr::Paren(Box::new(acc)))
    }

    fn try_parse_arrow_func(&mut self) -> Result<Option<Expr>> {
        let saved = self.pos;
        if !matches!(self.cur().kind, TokenKind::LParen) {
            return Ok(None);
        }
        self.bump(); // `(`
        let mut params = Vec::new();
        if !matches!(self.cur().kind, TokenKind::RParen) {
            loop {
                if matches!(self.cur().kind, TokenKind::Vararg) {
                    self.bump();
                    params.push(Param {
                        name: "...".to_string(),
                        default: None,
                        assign_self: false,
                    });
                } else {
                    let assign_self = if matches!(self.cur().kind, TokenKind::At) {
                        self.bump();
                        true
                    } else {
                        false
                    };
                    let name = match &self.cur().kind {
                        TokenKind::Ident(s) => {
                            let n = s.clone();
                            self.bump();
                            n
                        }
                        _ => {
                            self.pos = saved;
                            return Ok(None);
                        }
                    };
                    let default = if matches!(self.cur().kind, TokenKind::Eq) {
                        self.bump();
                        match self.parse_expr(false) {
                            Ok(d) => Some(d),
                            Err(_) => {
                                self.pos = saved;
                                return Ok(None);
                            }
                        }
                    } else {
                        None
                    };
                    params.push(Param {
                        name,
                        default,
                        assign_self,
                    });
                }

                if matches!(self.cur().kind, TokenKind::Comma) {
                    self.bump();
                } else {
                    break;
                }
            }
        }

        if !matches!(self.cur().kind, TokenKind::RParen) {
            self.pos = saved;
            return Ok(None);
        }
        self.bump(); // `)`

        let fat_arrow = match self.cur().kind {
            TokenKind::Arrow => false,
            TokenKind::FatArrow => true,
            _ => {
                self.pos = saved;
                return Ok(None);
            }
        };
        self.bump(); // `->` or `=>`

        let body = self.parse_func_body()?;
        Ok(Some(Expr::Func {
            params,
            fat_arrow,
            body,
        }))
    }

    fn parse_func_body(&mut self) -> Result<Vec<Stmt>> {
        if matches!(self.cur().kind, TokenKind::Indent) {
            self.parse_indented_block()
        } else if matches!(
            self.cur().kind,
            TokenKind::Newline
                | TokenKind::Dedent
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Comma
                | TokenKind::Semi
                | TokenKind::Eof
        ) {
            Ok(Vec::new())
        } else {
            Ok(vec![self.parse_inline_branch_stmt()?])
        }
    }

    fn parse_comp_clauses(&mut self, closing: TokenKind) -> Result<Vec<CompClause>> {
        let mut clauses = Vec::new();
        while self.cur().kind != closing && !matches!(self.cur().kind, TokenKind::Eof) {
            match self.cur().kind {
                TokenKind::For => {
                    self.bump();
                    let first_var = self.expect_ident()?;
                    if matches!(self.cur().kind, TokenKind::Eq) {
                        self.bump();
                        let start = self.parse_expr(false)?;
                        self.expect(TokenKind::Comma)?;
                        let end = self.parse_expr(false)?;
                        let step = if matches!(self.cur().kind, TokenKind::Comma) {
                            self.bump();
                            Some(self.parse_expr(false)?)
                        } else {
                            None
                        };
                        clauses.push(CompClause::ForNumeric {
                            var: first_var,
                            start,
                            end,
                            step,
                        });
                    } else {
                        let mut vars = vec![first_var];
                        while matches!(self.cur().kind, TokenKind::Comma) {
                            self.bump();
                            vars.push(self.expect_ident()?);
                        }
                        self.expect(TokenKind::In)?;
                        if matches!(self.cur().kind, TokenKind::Star) {
                            self.bump();
                            let list = self.parse_expr(false)?;
                            clauses.push(CompClause::ForList {
                                var: vars.into_iter().next().unwrap(),
                                list,
                            });
                        } else {
                            let mut iter = vec![self.parse_expr(false)?];
                            while matches!(self.cur().kind, TokenKind::Comma) {
                                self.bump();
                                iter.push(self.parse_expr(false)?);
                            }
                            clauses.push(CompClause::ForGeneric { vars, iter });
                        }
                    }
                }
                TokenKind::When => {
                    self.bump();
                    let cond = self.parse_expr(false)?;
                    clauses.push(CompClause::When(cond));
                }
                TokenKind::Newline => {
                    self.bump();
                }
                _ => {
                    return Err(self.err(format!(
                        "expected 'for', 'when', or {:?} in comprehension, found {:?}",
                        closing,
                        self.cur().kind
                    )));
                }
            }
        }
        Ok(clauses)
    }

    fn parse_list_comprehension(&mut self) -> Result<Expr> {
        self.expect(TokenKind::LBracket)?;
        let value = self.parse_expr(true)?;
        let clauses = self.parse_comp_clauses(TokenKind::RBracket)?;
        self.expect(TokenKind::RBracket)?;
        Ok(Expr::ListComp {
            value: Box::new(value),
            clauses,
        })
    }

    fn parse_table_or_comp(&mut self) -> Result<Expr> {
        self.expect(TokenKind::LBrace)?;
        self.skip_table_ws();
        if matches!(self.cur().kind, TokenKind::RBrace) {
            self.bump();
            return Ok(Expr::Table(Vec::new()));
        }

        // Speculatively check for table comprehension `{k, v for ...}`
        let saved = self.pos;
        if !matches!(self.cur().kind, TokenKind::Colon | TokenKind::LBracket)
            && !matches!(self.peek(1).kind, TokenKind::Colon | TokenKind::Eq)
        {
            if let Ok(key) = self.parse_expr(false) {
                if matches!(self.cur().kind, TokenKind::Comma) {
                    self.bump();
                    if let Ok(val) = self.parse_expr(true) {
                        if matches!(self.cur().kind, TokenKind::For) {
                            let clauses = self.parse_comp_clauses(TokenKind::RBrace)?;
                            self.expect(TokenKind::RBrace)?;
                            return Ok(Expr::TableComp {
                                key: Box::new(key),
                                value: Box::new(val),
                                clauses,
                            });
                        }
                    }
                }
            }
            self.pos = saved;
        }

        let mut entries = Vec::new();
        while !matches!(self.cur().kind, TokenKind::RBrace | TokenKind::Eof) {
            if matches!(self.cur().kind, TokenKind::Colon) {
                // `{:x}` shorthand for `{x = x}`
                self.bump();
                let name = self.expect_ident()?;
                entries.push(TableEntry::KeyVal(name.clone(), Expr::Ident(name)));
            } else if matches!(self.cur().kind, TokenKind::LBracket) {
                // `[key]: val` or `[key] = val`
                let entry_saved = self.pos;
                self.bump();
                let key = self.parse_expr(false)?;
                if matches!(self.cur().kind, TokenKind::RBracket)
                    && matches!(self.peek(1).kind, TokenKind::Colon | TokenKind::Eq)
                {
                    self.bump(); // `]`
                    self.bump(); // `:` or `=`
                    let val = self.parse_expr(false)?;
                    entries.push(TableEntry::ComputedKeyVal(key, val));
                } else {
                    // List comprehension as array element inside table literal
                    self.pos = entry_saved;
                    let val = self.parse_expr(false)?;
                    entries.push(TableEntry::Array(val));
                }
            } else if matches!(self.peek(1).kind, TokenKind::Colon | TokenKind::Eq)
                && self.can_be_field_key()
            {
                let key = self.expect_field_name()?;
                self.bump(); // `:` or `=`
                let val = self.parse_expr(false)?;
                entries.push(TableEntry::KeyVal(key, val));
            } else {
                let val = self.parse_expr(false)?;
                entries.push(TableEntry::Array(val));
            }

            // Entry separator: `,`, `;`, `Newline`, `Indent`, `Dedent`
            let mut had_sep = false;
            while matches!(
                self.cur().kind,
                TokenKind::Comma
                    | TokenKind::Semi
                    | TokenKind::Newline
                    | TokenKind::Indent
                    | TokenKind::Dedent
            ) {
                self.bump();
                had_sep = true;
            }
            if !had_sep {
                break;
            }
        }
        self.expect(TokenKind::RBrace)?;
        Ok(Expr::Table(entries))
    }

    fn can_be_field_key(&self) -> bool {
        matches!(
            self.cur().kind,
            TokenKind::Ident(_)
                | TokenKind::And
                | TokenKind::As
                | TokenKind::Break
                | TokenKind::Class
                | TokenKind::Continue
                | TokenKind::Do
                | TokenKind::Else
                | TokenKind::Elseif
                | TokenKind::Export
                | TokenKind::Extends
                | TokenKind::False
                | TokenKind::For
                | TokenKind::From
                | TokenKind::If
                | TokenKind::Import
                | TokenKind::In
                | TokenKind::Local
                | TokenKind::Nil
                | TokenKind::Not
                | TokenKind::Or
                | TokenKind::Return
                | TokenKind::Then
                | TokenKind::True
                | TokenKind::Unless
                | TokenKind::When
                | TokenKind::While
        )
    }

    fn skip_table_ws(&mut self) {
        while matches!(
            self.cur().kind,
            TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent
        ) {
            self.bump();
        }
    }
}

// ============================================================================
// Lua 5.4 Code Generator
// ============================================================================

#[derive(Default)]
struct Scope {
    locals: HashSet<String>,
    exported: HashSet<String>,
    export_all: bool,
    export_proper: bool,
}

struct Codegen {
    out: String,
    indent: usize,
    scopes: Vec<Scope>,
    temp_counter: usize,
    continue_labels: Vec<Option<String>>,
}

impl Codegen {
    fn new() -> Self {
        Self {
            out: String::new(),
            indent: 0,
            scopes: vec![Scope::default()],
            temp_counter: 0,
            continue_labels: Vec::new(),
        }
    }

    fn finish(self) -> String {
        self.out
    }

    fn fresh(&mut self, prefix: &str) -> String {
        let id = self.temp_counter;
        self.temp_counter += 1;
        format!("_{prefix}_{id}")
    }

    fn push_scope(&mut self) {
        self.scopes.push(Scope::default());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn declare_local(&mut self, name: &str) {
        if let Some(s) = self.scopes.last_mut() {
            s.locals.insert(name.to_string());
        }
    }

    fn declare_export(&mut self, name: &str) {
        if let Some(s) = self.scopes.last_mut() {
            s.exported.insert(name.to_string());
        }
    }

    fn is_declared(&self, name: &str) -> bool {
        for s in self.scopes.iter().rev() {
            if s.locals.contains(name) || s.exported.contains(name) {
                return true;
            }
        }
        false
    }

    fn should_export_by_default(&self, name: &str) -> bool {
        if let Some(s) = self.scopes.last() {
            if s.export_all {
                return true;
            }
            if s.export_proper && name.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                return true;
            }
        }
        false
    }

    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("  ");
        }
    }

    fn writeln(&mut self, line: &str) {
        self.write_indent();
        self.out.push_str(line);
        self.out.push('\n');
    }

    fn emit_program(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            self.emit_stmt(stmt);
        }
    }

    fn emit_block(&mut self, stmts: &[Stmt]) {
        self.push_scope();
        self.indent += 1;
        for stmt in stmts {
            self.emit_stmt(stmt);
        }
        self.indent -= 1;
        self.pop_scope();
    }

    fn emit_block_returning(&mut self, stmts: &[Stmt]) {
        self.push_scope();
        self.indent += 1;
        if let Some((last, init)) = stmts.split_last() {
            for stmt in init {
                self.emit_stmt(stmt);
            }
            self.emit_stmt_returning(last);
        }
        self.indent -= 1;
        self.pop_scope();
    }

    fn emit_stmt_returning(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::ExprStmt(expr) => self.emit_return_expr(expr),
            Stmt::If {
                negated,
                cond,
                then_block,
                elseifs,
                else_block,
            } => {
                let cond_lua = self.format_cond(*negated, cond);
                self.writeln(&format!("if {cond_lua} then"));
                self.emit_block_returning(then_block);
                for (ec, eb) in elseifs {
                    let ec_lua = self.expr_to_lua(ec);
                    self.writeln(&format!("elseif {ec_lua} then"));
                    self.emit_block_returning(eb);
                }
                if let Some(eb) = else_block {
                    self.writeln("else");
                    self.emit_block_returning(eb);
                }
                self.writeln("end");
            }
            Stmt::Do(body) => {
                self.writeln("do");
                self.emit_block_returning(body);
                self.writeln("end");
            }
            other => self.emit_stmt(other),
        }
    }

    fn emit_return_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::IfExpr {
                negated,
                cond,
                then_block,
                elseifs,
                else_block,
            } => {
                let cond_lua = self.format_cond(*negated, cond);
                self.writeln(&format!("if {cond_lua} then"));
                self.emit_block_returning(then_block);
                for (ec, eb) in elseifs {
                    let ec_lua = self.expr_to_lua(ec);
                    self.writeln(&format!("elseif {ec_lua} then"));
                    self.emit_block_returning(eb);
                }
                if let Some(eb) = else_block {
                    self.writeln("else");
                    self.emit_block_returning(eb);
                }
                self.writeln("end");
            }
            Expr::ListComp { value, clauses } => {
                let acc = self.emit_list_comp(value, clauses);
                self.writeln(&format!("return {acc}"));
            }
            Expr::TableComp {
                key,
                value,
                clauses,
            } => {
                let tbl = self.emit_table_comp(key, value, clauses);
                self.writeln(&format!("return {tbl}"));
            }
            _ => {
                let s = self.expr_to_lua(expr);
                self.writeln(&format!("return {s}"));
            }
        }
    }

    fn emit_block_assigning(&mut self, target_lua: &str, stmts: &[Stmt]) {
        self.push_scope();
        self.indent += 1;
        if let Some((last, init)) = stmts.split_last() {
            for stmt in init {
                self.emit_stmt(stmt);
            }
            match last {
                Stmt::ExprStmt(expr) => self.emit_assign_single(target_lua, expr),
                Stmt::If {
                    negated,
                    cond,
                    then_block,
                    elseifs,
                    else_block,
                } => {
                    let cond_lua = self.format_cond(*negated, cond);
                    self.writeln(&format!("if {cond_lua} then"));
                    self.emit_block_assigning(target_lua, then_block);
                    for (ec, eb) in elseifs {
                        let ec_lua = self.expr_to_lua(ec);
                        self.writeln(&format!("elseif {ec_lua} then"));
                        self.emit_block_assigning(target_lua, eb);
                    }
                    if let Some(eb) = else_block {
                        self.writeln("else");
                        self.emit_block_assigning(target_lua, eb);
                    }
                    self.writeln("end");
                }
                other => self.emit_stmt(other),
            }
        }
        self.indent -= 1;
        self.pop_scope();
    }

    fn emit_assign_single(&mut self, target_lua: &str, expr: &Expr) {
        match expr {
            Expr::IfExpr {
                negated,
                cond,
                then_block,
                elseifs,
                else_block,
            } => {
                let cond_lua = self.format_cond(*negated, cond);
                self.writeln(&format!("if {cond_lua} then"));
                self.emit_block_assigning(target_lua, then_block);
                for (ec, eb) in elseifs {
                    let ec_lua = self.expr_to_lua(ec);
                    self.writeln(&format!("elseif {ec_lua} then"));
                    self.emit_block_assigning(target_lua, eb);
                }
                if let Some(eb) = else_block {
                    self.writeln("else");
                    self.emit_block_assigning(target_lua, eb);
                }
                self.writeln("end");
            }
            Expr::ListComp { value, clauses } => {
                let acc = self.emit_list_comp(value, clauses);
                self.writeln(&format!("{target_lua} = {acc}"));
            }
            Expr::TableComp {
                key,
                value,
                clauses,
            } => {
                let tbl = self.emit_table_comp(key, value, clauses);
                self.writeln(&format!("{target_lua} = {tbl}"));
            }
            _ => {
                let val_lua = self.expr_to_lua(expr);
                self.writeln(&format!("{target_lua} = {val_lua}"));
            }
        }
    }

    fn format_cond(&mut self, negated: bool, cond: &Expr) -> String {
        let c = self.expr_to_lua(cond);
        if negated {
            format!("not ({c})")
        } else {
            c
        }
    }

    fn emit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Export(exp) => match exp {
                ExportStmt::All => {
                    if let Some(s) = self.scopes.last_mut() {
                        s.export_all = true;
                    }
                }
                ExportStmt::Proper => {
                    if let Some(s) = self.scopes.last_mut() {
                        s.export_proper = true;
                    }
                }
                ExportStmt::Names(names) => {
                    for n in names {
                        self.declare_export(n);
                    }
                }
                ExportStmt::Assign { names, values } => {
                    for n in names {
                        self.declare_export(n);
                    }
                    if names.len() == 1 && values.len() == 1 {
                        self.emit_assign_single(&names[0], &values[0]);
                    } else {
                        let lhs = names.join(", ");
                        let rhs: Vec<String> =
                            values.iter().map(|v| self.expr_to_lua(v)).collect();
                        self.writeln(&format!("{lhs} = {}", rhs.join(", ")));
                    }
                }
            },
            Stmt::Local { names, values } => {
                for n in names {
                    self.declare_local(n);
                }
                let lhs = names.join(", ");
                if let Some(vals) = values {
                    if names.len() == 1 && vals.len() == 1 && is_block_expr(&vals[0]) {
                        self.writeln(&format!("local {lhs}"));
                        self.emit_assign_single(&names[0], &vals[0]);
                    } else {
                        let rhs: Vec<String> = vals.iter().map(|v| self.expr_to_lua(v)).collect();
                        self.writeln(&format!("local {lhs} = {}", rhs.join(", ")));
                    }
                } else {
                    self.writeln(&format!("local {lhs}"));
                }
            }
            Stmt::Import { names, from } => {
                for (_, alias) in names {
                    self.declare_local(alias);
                }
                let from_lua = match from {
                    Expr::Ident(_) | Expr::Field(_, _) => self.expr_to_lua(from),
                    _ => {
                        let tmp = self.fresh("obj");
                        let f = self.expr_to_lua(from);
                        self.writeln(&format!("local {tmp} = {f}"));
                        tmp
                    }
                };
                let lhs: Vec<&str> = names.iter().map(|(_, alias)| alias.as_str()).collect();
                let rhs: Vec<String> = names
                    .iter()
                    .map(|(orig, _)| format!("{from_lua}.{orig}"))
                    .collect();
                self.writeln(&format!("local {} = {}", lhs.join(", "), rhs.join(", ")));
            }
            Stmt::Assign {
                targets,
                op,
                values,
            } => {
                if *op != AssignOp::Eq {
                    let target_lua = self.expr_to_lua(&targets[0]);
                    let val_lua = self.expr_to_lua(&values[0]);
                    let bin = match op {
                        AssignOp::Add => "+",
                        AssignOp::Sub => "-",
                        AssignOp::Mul => "*",
                        AssignOp::Div => "/",
                        AssignOp::Mod => "%",
                        AssignOp::Concat => "..",
                        AssignOp::Or => "or",
                        AssignOp::And => "and",
                        AssignOp::Eq => unreachable!(),
                    };
                    self.writeln(&format!("{target_lua} = {target_lua} {bin} {val_lua}"));
                    return;
                }

                // Determine which targets are newly-declared locals in MoonScript
                let mut new_locals = Vec::new();
                let mut all_new_simple = true;
                for t in targets {
                    if let Expr::Ident(name) = t {
                        if !self.is_declared(name) {
                            if self.should_export_by_default(name) {
                                self.declare_export(name);
                                all_new_simple = false;
                            } else {
                                new_locals.push(name.clone());
                            }
                        } else {
                            all_new_simple = false;
                        }
                    } else {
                        all_new_simple = false;
                    }
                }

                if targets.len() == 1 && values.len() == 1 {
                    let is_fn_or_block = matches!(
                        values[0],
                        Expr::Func { .. }
                            | Expr::IfExpr { .. }
                            | Expr::ListComp { .. }
                            | Expr::TableComp { .. }
                    );
                    if all_new_simple {
                        let name = &new_locals[0];
                        self.declare_local(name);
                        if is_fn_or_block {
                            // Forward-declare `local f` so recursive functions and multi-branch
                            // assignments work identically to upstream MoonScript.
                            self.writeln(&format!("local {name}"));
                            self.emit_assign_single(name, &values[0]);
                        } else {
                            let val_lua = self.expr_to_lua(&values[0]);
                            self.writeln(&format!("local {name} = {val_lua}"));
                        }
                    } else {
                        let target_lua = self.expr_to_lua(&targets[0]);
                        self.emit_assign_single(&target_lua, &values[0]);
                    }
                    return;
                }

                for n in &new_locals {
                    self.declare_local(n);
                }
                let lhs: Vec<String> = targets.iter().map(|t| self.expr_to_lua(t)).collect();
                let rhs: Vec<String> = values.iter().map(|v| self.expr_to_lua(v)).collect();
                if all_new_simple {
                    self.writeln(&format!("local {} = {}", lhs.join(", "), rhs.join(", ")));
                } else {
                    if !new_locals.is_empty() {
                        self.writeln(&format!("local {}", new_locals.join(", ")));
                    }
                    self.writeln(&format!("{} = {}", lhs.join(", "), rhs.join(", ")));
                }
            }
            Stmt::Return(vals) => {
                if vals.is_empty() {
                    self.writeln("return");
                } else if vals.len() == 1 {
                    self.emit_return_expr(&vals[0]);
                } else {
                    let parts: Vec<String> = vals.iter().map(|v| self.expr_to_lua(v)).collect();
                    self.writeln(&format!("return {}", parts.join(", ")));
                }
            }
            Stmt::Break => self.writeln("break"),
            Stmt::Continue => {
                if let Some(Some(label)) = self.continue_labels.last() {
                    let lbl = label.clone();
                    self.writeln(&format!("goto {lbl}"));
                }
            }
            Stmt::If {
                negated,
                cond,
                then_block,
                elseifs,
                else_block,
            } => {
                let cond_lua = self.format_cond(*negated, cond);
                self.writeln(&format!("if {cond_lua} then"));
                self.emit_block(then_block);
                for (ec, eb) in elseifs {
                    let ec_lua = self.expr_to_lua(ec);
                    self.writeln(&format!("elseif {ec_lua} then"));
                    self.emit_block(eb);
                }
                if let Some(eb) = else_block {
                    self.writeln("else");
                    self.emit_block(eb);
                }
                self.writeln("end");
            }
            Stmt::While {
                negated,
                cond,
                body,
            } => {
                let cond_lua = self.format_cond(*negated, cond);
                let cont_label = if block_has_continue(body) {
                    Some(self.fresh("continue"))
                } else {
                    None
                };
                self.writeln(&format!("while {cond_lua} do"));
                self.continue_labels.push(cont_label.clone());
                self.emit_loop_body(body, cont_label.as_deref(), &[]);
                self.continue_labels.pop();
                self.writeln("end");
            }
            Stmt::ForNumeric {
                var,
                start,
                end,
                step,
                body,
            } => {
                let s = self.expr_to_lua(start);
                let e = self.expr_to_lua(end);
                let header = if let Some(st) = step {
                    let st_lua = self.expr_to_lua(st);
                    format!("for {var} = {s}, {e}, {st_lua} do")
                } else {
                    format!("for {var} = {s}, {e} do")
                };
                let cont_label = if block_has_continue(body) {
                    Some(self.fresh("continue"))
                } else {
                    None
                };
                self.writeln(&header);
                self.continue_labels.push(cont_label.clone());
                self.emit_loop_body(body, cont_label.as_deref(), &[var.as_str()]);
                self.continue_labels.pop();
                self.writeln("end");
            }
            Stmt::ForGeneric { vars, iter, body } => {
                let iters: Vec<String> = iter.iter().map(|e| self.expr_to_lua(e)).collect();
                let cont_label = if block_has_continue(body) {
                    Some(self.fresh("continue"))
                } else {
                    None
                };
                self.writeln(&format!(
                    "for {} in {} do",
                    vars.join(", "),
                    iters.join(", ")
                ));
                self.continue_labels.push(cont_label.clone());
                let var_refs: Vec<&str> = vars.iter().map(String::as_str).collect();
                self.emit_loop_body(body, cont_label.as_deref(), &var_refs);
                self.continue_labels.pop();
                self.writeln("end");
            }
            Stmt::ForList { var, list, body } => {
                let list_var = match list {
                    Expr::Ident(name) => name.clone(),
                    _ => {
                        let tmp = self.fresh("list");
                        let l = self.expr_to_lua(list);
                        self.writeln(&format!("local {tmp} = {l}"));
                        tmp
                    }
                };
                let idx = self.fresh("index");
                let cont_label = if block_has_continue(body) {
                    Some(self.fresh("continue"))
                } else {
                    None
                };
                self.writeln(&format!("for {idx} = 1, #{list_var} do"));
                self.push_scope();
                self.indent += 1;
                self.declare_local(var);
                self.writeln(&format!("local {var} = {list_var}[{idx}]"));
                self.continue_labels.push(cont_label.clone());
                for s in body {
                    self.emit_stmt(s);
                }
                self.continue_labels.pop();
                if let Some(lbl) = &cont_label {
                    self.writeln(&format!("::{lbl}::"));
                }
                self.indent -= 1;
                self.pop_scope();
                self.writeln("end");
            }
            Stmt::Do(body) => {
                self.writeln("do");
                self.emit_block(body);
                self.writeln("end");
            }
            Stmt::Class {
                name,
                exported,
                parent,
                items,
            } => self.emit_class(name.as_deref(), *exported, parent.as_ref(), items),
            Stmt::ExprStmt(expr) => {
                let s = self.expr_to_lua(expr);
                self.writeln(&s);
            }
        }
    }

    fn emit_loop_body(&mut self, body: &[Stmt], cont_label: Option<&str>, loop_vars: &[&str]) {
        self.push_scope();
        self.indent += 1;
        for v in loop_vars {
            self.declare_local(v);
        }
        for s in body {
            self.emit_stmt(s);
        }
        if let Some(lbl) = cont_label {
            self.writeln(&format!("::{lbl}::"));
        }
        self.indent -= 1;
        self.pop_scope();
    }

    fn emit_class(
        &mut self,
        name: Option<&str>,
        exported: bool,
        parent: Option<&Expr>,
        items: &[ClassItem],
    ) {
        if let Some(cls_name) = name {
            if exported || self.should_export_by_default(cls_name) {
                self.declare_export(cls_name);
            } else if !self.is_declared(cls_name) {
                self.declare_local(cls_name);
                self.writeln(&format!("local {cls_name}"));
            }
        }

        let cls_var = self.fresh("class");
        let base_var = self.fresh("base");
        let parent_var = parent.map(|_| self.fresh("parent"));

        self.writeln("do");
        self.push_scope();
        self.indent += 1;
        self.writeln(&format!("local {cls_var}"));
        if let (Some(pv), Some(pe)) = (&parent_var, parent) {
            let p_lua = self.expr_to_lua(pe);
            self.writeln(&format!("local {pv} = {p_lua}"));
        }

        let mut init_expr: Option<&Expr> = None;
        let mut methods: Vec<(&str, &Expr)> = Vec::new();
        let mut class_props: Vec<(&str, &Expr)> = Vec::new();
        let mut extra_stmts: Vec<&Stmt> = Vec::new();

        for item in items {
            match item {
                ClassItem::Method { name: m, value } if m == "new" => {
                    init_expr = Some(value);
                }
                ClassItem::Method { name: m, value } => {
                    methods.push((m.as_str(), value));
                }
                ClassItem::ClassProp { name: p, value } => {
                    class_props.push((p.as_str(), value));
                }
                ClassItem::Stmt(s) => extra_stmts.push(s),
            }
        }

        self.writeln(&format!("local {base_var} = {{"));
        self.indent += 1;
        for (mname, mval) in &methods {
            let v_lua = self.expr_to_lua(mval);
            self.writeln(&format!("{mname} = {v_lua},"));
        }
        self.indent -= 1;
        self.writeln("}");
        self.writeln(&format!("{base_var}.__index = {base_var}"));
        if let Some(pv) = &parent_var {
            self.writeln(&format!("setmetatable({base_var}, {pv}.__base)"));
        }

        let init_lua = if let Some(ie) = init_expr {
            self.expr_to_lua(ie)
        } else if let Some(pv) = &parent_var {
            format!("function(self, ...) return {pv}.__init(self, ...) end")
        } else {
            "function() end".to_string()
        };

        let cname_lit = name
            .map(|n| format!("\"{n}\""))
            .unwrap_or_else(|| "nil".to_string());

        self.writeln(&format!("{cls_var} = setmetatable({{"));
        self.indent += 1;
        self.writeln(&format!("__init = {init_lua},"));
        self.writeln(&format!("__base = {base_var},"));
        self.writeln(&format!("__name = {cname_lit},"));
        if let Some(pv) = &parent_var {
            self.writeln(&format!("__parent = {pv},"));
        }
        self.indent -= 1;
        self.writeln("}, {");
        self.indent += 1;
        if let Some(pv) = &parent_var {
            self.writeln(&format!(
                "__index = function(cls, name) local val = rawget({base_var}, name); if val == nil then return {pv}[name] else return val end end,"
            ));
        } else {
            self.writeln(&format!("__index = {base_var},"));
        }
        let self_var = self.fresh("self");
        self.writeln(&format!(
            "__call = function(cls, ...) local {self_var} = setmetatable({{}}, {base_var}); cls.__init({self_var}, ...); return {self_var} end"
        ));
        self.indent -= 1;
        self.writeln("})");
        self.writeln(&format!("{base_var}.__class = {cls_var}"));

        for (pname, pval) in class_props {
            let v_lua = self.expr_to_lua(pval);
            self.writeln(&format!("{cls_var}.{pname} = {v_lua}"));
        }
        for s in extra_stmts {
            self.emit_stmt(s);
        }
        if let Some(cls_name) = name {
            self.writeln(&format!("{cls_name} = {cls_var}"));
        }

        self.indent -= 1;
        self.pop_scope();
        self.writeln("end");
    }

    fn emit_list_comp(&mut self, value: &Expr, clauses: &[CompClause]) -> String {
        let accum = self.fresh("accum");
        let len_var = self.fresh("len");
        self.writeln(&format!("local {accum} = {{}}"));
        self.writeln(&format!("local {len_var} = 1"));
        self.emit_comp_clauses(clauses, |cg| {
            let val_lua = cg.expr_to_lua(value);
            cg.writeln(&format!("{accum}[{len_var}] = {val_lua}"));
            cg.writeln(&format!("{len_var} = {len_var} + 1"));
        });
        accum
    }

    fn emit_table_comp(&mut self, key: &Expr, value: &Expr, clauses: &[CompClause]) -> String {
        let tbl = self.fresh("tbl");
        self.writeln(&format!("local {tbl} = {{}}"));
        self.emit_comp_clauses(clauses, |cg| {
            let k_lua = cg.expr_to_lua(key);
            let v_lua = cg.expr_to_lua(value);
            cg.writeln(&format!("{tbl}[{k_lua}] = {v_lua}"));
        });
        tbl
    }

    fn emit_comp_clauses<F>(&mut self, clauses: &[CompClause], emit_leaf: F)
    where
        F: FnOnce(&mut Self),
    {
        let Some((first, rest)) = clauses.split_first() else {
            emit_leaf(self);
            return;
        };

        match first {
            CompClause::ForList { var, list } => {
                let list_var = match list {
                    Expr::Ident(name) => name.clone(),
                    _ => {
                        let tmp = self.fresh("list");
                        let l = self.expr_to_lua(list);
                        self.writeln(&format!("local {tmp} = {l}"));
                        tmp
                    }
                };
                let idx = self.fresh("index");
                self.writeln(&format!("for {idx} = 1, #{list_var} do"));
                self.push_scope();
                self.indent += 1;
                self.declare_local(var);
                self.writeln(&format!("local {var} = {list_var}[{idx}]"));
                self.emit_comp_clauses(rest, emit_leaf);
                self.indent -= 1;
                self.pop_scope();
                self.writeln("end");
            }
            CompClause::ForGeneric { vars, iter } => {
                let iters: Vec<String> = iter.iter().map(|e| self.expr_to_lua(e)).collect();
                self.writeln(&format!(
                    "for {} in {} do",
                    vars.join(", "),
                    iters.join(", ")
                ));
                self.push_scope();
                self.indent += 1;
                for v in vars {
                    self.declare_local(v);
                }
                self.emit_comp_clauses(rest, emit_leaf);
                self.indent -= 1;
                self.pop_scope();
                self.writeln("end");
            }
            CompClause::ForNumeric {
                var,
                start,
                end,
                step,
            } => {
                let s = self.expr_to_lua(start);
                let e = self.expr_to_lua(end);
                let header = if let Some(st) = step {
                    let st_lua = self.expr_to_lua(st);
                    format!("for {var} = {s}, {e}, {st_lua} do")
                } else {
                    format!("for {var} = {s}, {e} do")
                };
                self.writeln(&header);
                self.push_scope();
                self.indent += 1;
                self.declare_local(var);
                self.emit_comp_clauses(rest, emit_leaf);
                self.indent -= 1;
                self.pop_scope();
                self.writeln("end");
            }
            CompClause::When(cond) => {
                let cond_lua = self.expr_to_lua(cond);
                self.writeln(&format!("if {cond_lua} then"));
                self.push_scope();
                self.indent += 1;
                self.emit_comp_clauses(rest, emit_leaf);
                self.indent -= 1;
                self.pop_scope();
                self.writeln("end");
            }
        }
    }

    fn expr_to_lua(&mut self, expr: &Expr) -> String {
        match expr {
            Expr::Nil => "nil".to_string(),
            Expr::Bool(true) => "true".to_string(),
            Expr::Bool(false) => "false".to_string(),
            Expr::Number(n) => n.clone(),
            Expr::StringLit(s) => s.clone(),
            Expr::Vararg => "...".to_string(),
            Expr::SelfRef => "self".to_string(),
            Expr::SelfClass => "self.__class".to_string(),
            Expr::Ident(s) => s.clone(),
            Expr::Field(obj, field) => {
                let o = self.expr_to_lua(obj);
                format!("{o}.{field}")
            }
            Expr::Index(obj, idx) => {
                let o = self.expr_to_lua(obj);
                let i = self.expr_to_lua(idx);
                format!("{o}[{i}]")
            }
            Expr::Call { callee, args } => {
                let c = self.expr_to_lua(callee);
                let a: Vec<String> = args.iter().map(|e| self.expr_to_lua(e)).collect();
                format!("{c}({})", a.join(", "))
            }
            Expr::MethodCall {
                object,
                method,
                args,
            } => {
                let o = self.expr_to_lua(object);
                let a: Vec<String> = args.iter().map(|e| self.expr_to_lua(e)).collect();
                format!("{o}:{method}({})", a.join(", "))
            }
            Expr::Unary { op, expr } => {
                let e = self.expr_to_lua(expr);
                match op {
                    UnaryOp::Not => format!("not {e}"),
                    UnaryOp::Neg => format!("-{e}"),
                    UnaryOp::Len => format!("#{e}"),
                    UnaryOp::BitNot => format!("~{e}"),
                }
            }
            Expr::Binary { op, left, right } => {
                let l = self.expr_to_lua(left);
                let r = self.expr_to_lua(right);
                format!("{l} {} {r}", op.lua_str())
            }
            Expr::Paren(inner) => {
                let s = self.expr_to_lua(inner);
                format!("({s})")
            }
            Expr::Table(entries) => {
                if entries.is_empty() {
                    return "{}".to_string();
                }
                let mut parts = Vec::with_capacity(entries.len());
                for entry in entries {
                    match entry {
                        TableEntry::Array(e) => parts.push(self.expr_to_lua(e)),
                        TableEntry::KeyVal(k, v) => {
                            let vl = self.expr_to_lua(v);
                            parts.push(format!("{k} = {vl}"));
                        }
                        TableEntry::ComputedKeyVal(k, v) => {
                            let kl = self.expr_to_lua(k);
                            let vl = self.expr_to_lua(v);
                            parts.push(format!("[{kl}] = {vl}"));
                        }
                    }
                }
                format!("{{ {} }}", parts.join(", "))
            }
            Expr::Func {
                params,
                fat_arrow,
                body,
            } => {
                let mut param_names = Vec::new();
                if *fat_arrow {
                    param_names.push("self".to_string());
                }
                for p in params {
                    param_names.push(p.name.clone());
                }

                // Render function body into a sub-Codegen preserving indent & outer scopes
                let mut sub = Codegen {
                    out: String::new(),
                    indent: self.indent,
                    scopes: self
                        .scopes
                        .iter()
                        .map(|s| Scope {
                            locals: s.locals.clone(),
                            exported: s.exported.clone(),
                            export_all: s.export_all,
                            export_proper: s.export_proper,
                        })
                        .collect(),
                    temp_counter: self.temp_counter,
                    continue_labels: Vec::new(),
                };
                sub.out
                    .push_str(&format!("function({})\n", param_names.join(", ")));
                sub.push_scope();
                sub.indent += 1;
                for pn in &param_names {
                    if pn != "..." {
                        sub.declare_local(pn);
                    }
                }
                // Default parameters & `@param` self-assignments
                for p in params {
                    if let Some(def) = &p.default {
                        let d_lua = sub.expr_to_lua(def);
                        sub.writeln(&format!("if {} == nil then {} = {d_lua} end", p.name, p.name));
                    }
                    if p.assign_self {
                        sub.writeln(&format!("self.{} = {}", p.name, p.name));
                    }
                }
                if let Some((last, init)) = body.split_last() {
                    for s in init {
                        sub.emit_stmt(s);
                    }
                    sub.emit_stmt_returning(last);
                }
                sub.indent -= 1;
                sub.pop_scope();
                sub.write_indent();
                sub.out.push_str("end");
                self.temp_counter = sub.temp_counter;
                sub.out
            }
            // Block expressions used inline inside another expression wrap cleanly in an IIFE
            Expr::IfExpr { .. } | Expr::ListComp { .. } | Expr::TableComp { .. } => {
                let mut sub = Codegen {
                    out: String::new(),
                    indent: self.indent,
                    scopes: self
                        .scopes
                        .iter()
                        .map(|s| Scope {
                            locals: s.locals.clone(),
                            exported: s.exported.clone(),
                            export_all: s.export_all,
                            export_proper: s.export_proper,
                        })
                        .collect(),
                    temp_counter: self.temp_counter,
                    continue_labels: Vec::new(),
                };
                sub.out.push_str("(function()\n");
                sub.push_scope();
                sub.indent += 1;
                sub.emit_return_expr(expr);
                sub.indent -= 1;
                sub.pop_scope();
                sub.write_indent();
                sub.out.push_str("end)()");
                self.temp_counter = sub.temp_counter;
                sub.out
            }
        }
    }
}

fn is_block_expr(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::IfExpr { .. } | Expr::ListComp { .. } | Expr::TableComp { .. }
    )
}

fn block_has_continue(stmts: &[Stmt]) -> bool {
    for stmt in stmts {
        match stmt {
            Stmt::Continue => return true,
            Stmt::If {
                then_block,
                elseifs,
                else_block,
                ..
            } => {
                if block_has_continue(then_block)
                    || elseifs.iter().any(|(_, b)| block_has_continue(b))
                    || else_block.as_deref().is_some_and(block_has_continue)
                {
                    return true;
                }
            }
            Stmt::Do(b) => {
                if block_has_continue(b) {
                    return true;
                }
            }
            // Inner loops / functions own their own continue scope
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;

    fn eval_moon<R: mlua::FromLua>(src: &str) -> R {
        let lua_src = compile_moonscript_to_lua(src).expect("compile moonscript");
        let lua = Lua::new();
        lua.load(&lua_src)
            .eval::<R>()
            .unwrap_or_else(|e| panic!("Lua runtime error: {e}\n--- Generated Lua ---\n{lua_src}"))
    }

    #[test]
    fn transpiles_arrows_implicit_returns_and_scoping() {
        let res: i64 = eval_moon(
            r#"
add = (a, b = 10) ->
    a + b

fact = (n) ->
    if n <= 1
        1
    else
        n * fact(n - 1)

return add(5) + fact(5)
"#,
        );
        assert_eq!(res, 15 + 120);
    }

    #[test]
    fn transpiles_comprehensions_star_loops_and_if_expr() {
        let res: i64 = eval_moon(
            r#"
nums = {1, 2, 3, 4, 5, 6}
evens = [x * 10 for x in *nums when x % 2 == 0]
label = if #evens == 3
    "ok"
else
    "bad"

sum = 0
for v in *evens
    sum += v

return if label == "ok" then sum else -1
"#,
        );
        assert_eq!(res, 120);
    }

    #[test]
    fn transpiles_classes_methods_compound_assign_and_interp() {
        let res: String = eval_moon(
            r##"
class Greeter
    new: (@prefix) =>
    greet: (name) =>
        s = "#{@prefix}, #{name}"
        s ..= "!"
        s

g = Greeter "Hello"
return g\greet "MoonScript"
"##,
        );
        assert_eq!(res, "Hello, MoonScript!");
    }

    #[test]
    fn transpiles_export_import_continue_and_not_eq() {
        let res: i64 = eval_moon(
            r#"
import floor from math
export global_val = floor 3.9

total = 0
for i = 1, 5
    continue if i == 3
    total += i if i != 5

return total + global_val
"#,
        );
        // i=1 (+1), i=2 (+2), i=3 (continue), i=4 (+4), i=5 (skipped) => 7 + 3 = 10
        assert_eq!(res, 10);
    }

    #[test]
    fn transpiles_real_upstream_select_overlaps_moon() {
        let moon_src = include_str!("../../../assets/automation/autoload/select-overlaps.moon");
        let lua_src =
            compile_moonscript_to_lua(moon_src).expect("select-overlaps.moon should transpile");
        assert!(lua_src.contains("script_name = tr(\"Select overlaps\")"));
        assert!(lua_src.contains("aegisub.register_macro(script_name, script_description, select_overlaps)"));

        // Verify Lua 5.4 syntax compiles with zero syntax errors
        let lua = Lua::new();
        lua.load(&lua_src)
            .into_function()
            .unwrap_or_else(|e| panic!("invalid generated Lua: {e}\n{lua_src}"));
    }
}
