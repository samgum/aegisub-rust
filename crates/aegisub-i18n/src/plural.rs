//! Safe GNU gettext plural-expression parser and evaluator.
//!
//! Parses standard C-style `Plural-Forms` expressions (`nplurals=N; plural=EXPR;`)
//! into a small AST and evaluates them safely without panics (protecting against
//! division/modulo by zero and excessive nesting depth). Also provides built-in
//! fallback rules for all 34 languages in `assets/po/LINGUAS` plus English.

use thiserror::Error;

const MAX_PARSE_DEPTH: usize = 64;

/// Errors produced when parsing a GNU gettext plural expression.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PluralError {
    /// Empty plural expression.
    #[error("plural expression is empty")]
    EmptyExpression,

    /// Unexpected token or character at byte offset `pos`.
    #[error("plural expression syntax error at byte {pos}: {message}")]
    UnexpectedToken { pos: usize, message: String },

    /// Reached end of input while expecting more tokens.
    #[error("unexpected end of plural expression")]
    UnexpectedEnd,

    /// Nesting depth exceeded safety limit.
    #[error("plural expression exceeded maximum nesting depth ({MAX_PARSE_DEPTH})")]
    MaxDepthExceeded,
}

/// A compiled GNU gettext plural selection rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluralRule {
    nplurals: usize,
    expr: Expr,
}

impl Default for PluralRule {
    fn default() -> Self {
        // Default Germanic / English rule: `nplurals=2; plural=(n != 1);`
        Self {
            nplurals: 2,
            expr: Expr::Ne(Box::new(Expr::VarN), Box::new(Expr::Num(1))),
        }
    }
}

impl PluralRule {
    /// Compile a plural expression with the given `nplurals` count.
    pub fn parse(nplurals: usize, expr_str: &str) -> Result<Self, PluralError> {
        let trimmed = expr_str.trim().trim_end_matches(';').trim();
        if trimmed.is_empty() {
            return Err(PluralError::EmptyExpression);
        }
        let tokens = tokenize(trimmed)?;
        let mut parser = Parser::new(&tokens);
        let expr = parser.parse_expr()?;
        if let Some((tok, pos)) = parser.peek_with_pos() {
            return Err(PluralError::UnexpectedToken {
                pos,
                message: format!("unexpected trailing token {tok:?}"),
            });
        }
        Ok(Self {
            nplurals: nplurals.max(1),
            expr,
        })
    }

    /// Parse a full `Plural-Forms` header value such as
    /// `"nplurals=3; plural=(n==1) ? 0 : (n>=2 && n<=4) ? 1 : 2;"`.
    pub fn parse_header(header_value: &str) -> Result<Self, PluralError> {
        let mut nplurals: Option<usize> = None;
        let mut plural_expr: Option<&str> = None;

        for part in header_value.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((k, v)) = part.split_once('=') {
                let k = k.trim();
                let v = v.trim();
                if k.eq_ignore_ascii_case("nplurals") {
                    if let Ok(n) = v.parse::<usize>() {
                        nplurals = Some(n);
                    }
                } else if k.eq_ignore_ascii_case("plural") && !v.is_empty() {
                    plural_expr = Some(v);
                }
            }
        }

        let expr = plural_expr.ok_or(PluralError::EmptyExpression)?;
        Self::parse(nplurals.unwrap_or(2), expr)
    }

    /// Return the standard GNU gettext plural rule for a language/locale code.
    ///
    /// Covers all 34 languages in `assets/po/LINGUAS` as well as English and
    /// common regional/BCP-47 variants.
    pub fn for_language(code: &str) -> Self {
        // Normalize separators and strip encoding/modifier for base lookup.
        let normalized = code
            .split('.')
            .next()
            .unwrap_or(code)
            .split('@')
            .next()
            .unwrap_or(code)
            .replace('-', "_");
        let lower = normalized.to_ascii_lowercase();
        let base = lower.split('_').next().unwrap_or(lower.as_str());

        let (nplurals, expr): (usize, &str) = match lower.as_str() {
            "pt_br" | "fr_fr" => (2, "n > 1"),
            "pt_pt" => (2, "n != 1"),
            _ => match base {
                // 1 form (CJK, Southeast Asian, etc.)
                "ja" | "ko" | "th" | "vi" | "id" | "zh" => (1, "0"),
                // 2 forms: 0 and 1 are singular (`n > 1`)
                "fr" | "fa" => (2, "n > 1"),
                // 2 forms: only 1 is singular (`n != 1`)
                "en" | "bg" | "ca" | "da" | "de" | "el" | "es" | "eu" | "fi" | "gl" | "hu"
                | "it" | "nl" | "pt" | "sv" | "tr" => (2, "n != 1"),
                // 3 forms: Czech
                "cs" => (3, "(n==1) ? 0 : (n>=2 && n<=4) ? 1 : 2"),
                // 3 forms: Lithuanian
                "lt" => (
                    3,
                    "n%10==1 && (n%100<11 || n%100>19) ? 0 : n%10>=2 && n%10<=9 && (n%100<11 || n%100>19) ? 1 : 2",
                ),
                // 3 forms: Polish
                "pl" => (
                    3,
                    "n==1 ? 0 : n%10>=2 && n%10<=4 && (n%100<10 || n%100>=20) ? 1 : 2",
                ),
                // 3 forms: East/South Slavic (Russian, Ukrainian, Serbian)
                "ru" | "uk" | "sr" => (
                    3,
                    "n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<12 || n%100>14) ? 1 : 2",
                ),
                // 4 forms: Belarusian
                "be" => (
                    4,
                    "n%10==1 && n%100!=11 ? 0 : n%10>=2 && n%10<=4 && (n%100<12 || n%100>14) ? 1 : n%10==0 || (n%10>=5 && n%10<=9) || (n%100>=11 && n%100<=14) ? 2 : 3",
                ),
                // 6 forms: Arabic
                "ar" => (
                    6,
                    "n==0 ? 0 : n==1 ? 1 : n==2 ? 2 : n%100>=3 && n%100<=10 ? 3 : n%100>=11 ? 4 : 5",
                ),
                _ => (2, "n != 1"),
            },
        };

        Self::parse(nplurals, expr).unwrap_or_default()
    }

    /// Number of plural forms declared by this rule.
    pub fn nplurals(&self) -> usize {
        self.nplurals
    }

    /// Evaluate the plural form index for count `n`, clamped to `0..self.nplurals`.
    pub fn evaluate(&self, n: u64) -> usize {
        let raw = self.expr.eval(n);
        let max_idx = self.nplurals.saturating_sub(1);
        usize::try_from(raw).unwrap_or(max_idx).min(max_idx)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expr {
    Num(u64),
    VarN,
    Not(Box<Expr>),
    Neg(Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
    Div(Box<Expr>, Box<Expr>),
    Rem(Box<Expr>, Box<Expr>),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Lt(Box<Expr>, Box<Expr>),
    Le(Box<Expr>, Box<Expr>),
    Gt(Box<Expr>, Box<Expr>),
    Ge(Box<Expr>, Box<Expr>),
    Eq(Box<Expr>, Box<Expr>),
    Ne(Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
}

impl Expr {
    fn eval(&self, n: u64) -> u64 {
        match self {
            Expr::Num(v) => *v,
            Expr::VarN => n,
            Expr::Not(e) => u64::from(e.eval(n) == 0),
            Expr::Neg(e) => e.eval(n).wrapping_neg(),
            Expr::Mul(l, r) => l.eval(n).wrapping_mul(r.eval(n)),
            Expr::Div(l, r) => {
                let rv = r.eval(n);
                if rv == 0 {
                    0
                } else {
                    l.eval(n) / rv
                }
            }
            Expr::Rem(l, r) => {
                let rv = r.eval(n);
                if rv == 0 {
                    0
                } else {
                    l.eval(n) % rv
                }
            }
            Expr::Add(l, r) => l.eval(n).wrapping_add(r.eval(n)),
            Expr::Sub(l, r) => l.eval(n).wrapping_sub(r.eval(n)),
            Expr::Lt(l, r) => u64::from(l.eval(n) < r.eval(n)),
            Expr::Le(l, r) => u64::from(l.eval(n) <= r.eval(n)),
            Expr::Gt(l, r) => u64::from(l.eval(n) > r.eval(n)),
            Expr::Ge(l, r) => u64::from(l.eval(n) >= r.eval(n)),
            Expr::Eq(l, r) => u64::from(l.eval(n) == r.eval(n)),
            Expr::Ne(l, r) => u64::from(l.eval(n) != r.eval(n)),
            Expr::And(l, r) => u64::from(l.eval(n) != 0 && r.eval(n) != 0),
            Expr::Or(l, r) => u64::from(l.eval(n) != 0 || r.eval(n) != 0),
            Expr::Ternary(cond, then_e, else_e) => {
                if cond.eval(n) != 0 {
                    then_e.eval(n)
                } else {
                    else_e.eval(n)
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Num(u64),
    VarN,
    LParen,
    RParen,
    Question,
    Colon,
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Bang,
}

fn tokenize(input: &str) -> Result<Vec<(Token, usize)>, PluralError> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        if b.is_ascii_digit() {
            let start = i;
            let mut val: u64 = 0;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                let d = (bytes[i] - b'0') as u64;
                val = val.saturating_mul(10).saturating_add(d);
                i += 1;
            }
            tokens.push((Token::Num(val), start));
            continue;
        }

        if b == b'n' {
            // Ensure `n` is not part of a longer identifier.
            if i + 1 < bytes.len() && (bytes[i + 1].is_ascii_alphanumeric() || bytes[i + 1] == b'_')
            {
                return Err(PluralError::UnexpectedToken {
                    pos: i,
                    message: "only variable 'n' is allowed in plural expressions".to_string(),
                });
            }
            tokens.push((Token::VarN, i));
            i += 1;
            continue;
        }

        let next = bytes.get(i + 1).copied();
        match (b, next) {
            (b'|', Some(b'|')) => {
                tokens.push((Token::Or, i));
                i += 2;
            }
            (b'&', Some(b'&')) => {
                tokens.push((Token::And, i));
                i += 2;
            }
            (b'=', Some(b'=')) => {
                tokens.push((Token::Eq, i));
                i += 2;
            }
            (b'!', Some(b'=')) => {
                tokens.push((Token::Ne, i));
                i += 2;
            }
            (b'<', Some(b'=')) => {
                tokens.push((Token::Le, i));
                i += 2;
            }
            (b'>', Some(b'=')) => {
                tokens.push((Token::Ge, i));
                i += 2;
            }
            (b'(', _) => {
                tokens.push((Token::LParen, i));
                i += 1;
            }
            (b')', _) => {
                tokens.push((Token::RParen, i));
                i += 1;
            }
            (b'?', _) => {
                tokens.push((Token::Question, i));
                i += 1;
            }
            (b':', _) => {
                tokens.push((Token::Colon, i));
                i += 1;
            }
            (b'<', _) => {
                tokens.push((Token::Lt, i));
                i += 1;
            }
            (b'>', _) => {
                tokens.push((Token::Gt, i));
                i += 1;
            }
            (b'+', _) => {
                tokens.push((Token::Plus, i));
                i += 1;
            }
            (b'-', _) => {
                tokens.push((Token::Minus, i));
                i += 1;
            }
            (b'*', _) => {
                tokens.push((Token::Star, i));
                i += 1;
            }
            (b'/', _) => {
                tokens.push((Token::Slash, i));
                i += 1;
            }
            (b'%', _) => {
                tokens.push((Token::Percent, i));
                i += 1;
            }
            (b'!', _) => {
                tokens.push((Token::Bang, i));
                i += 1;
            }
            _ => {
                return Err(PluralError::UnexpectedToken {
                    pos: i,
                    message: format!("unexpected character '{}'", b as char),
                });
            }
        }
    }

    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [(Token, usize)],
    pos: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [(Token, usize)]) -> Self {
        Self {
            tokens,
            pos: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.pos).map(|(t, _)| *t)
    }

    fn peek_with_pos(&self) -> Option<(Token, usize)> {
        self.tokens.get(self.pos).copied()
    }

    fn next(&mut self) -> Option<(Token, usize)> {
        let item = self.tokens.get(self.pos).copied();
        if item.is_some() {
            self.pos += 1;
        }
        item
    }

    fn consume(&mut self, expected: Token) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: Token) -> Result<(), PluralError> {
        match self.next() {
            Some((tok, _)) if tok == expected => Ok(()),
            Some((tok, pos)) => Err(PluralError::UnexpectedToken {
                pos,
                message: format!("expected {expected:?}, found {tok:?}"),
            }),
            None => Err(PluralError::UnexpectedEnd),
        }
    }

    fn enter_depth(&mut self) -> Result<(), PluralError> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err(PluralError::MaxDepthExceeded);
        }
        Ok(())
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_expr(&mut self) -> Result<Expr, PluralError> {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<Expr, PluralError> {
        self.enter_depth()?;
        let res: Result<Expr, PluralError> = (|| {
            let cond = self.parse_or()?;
            if self.consume(Token::Question) {
                let then_expr = self.parse_ternary()?;
                self.expect(Token::Colon)?;
                let else_expr = self.parse_ternary()?;
                Ok(Expr::Ternary(
                    Box::new(cond),
                    Box::new(then_expr),
                    Box::new(else_expr),
                ))
            } else {
                Ok(cond)
            }
        })();
        self.leave_depth();
        res
    }

    fn parse_or(&mut self) -> Result<Expr, PluralError> {
        let mut lhs = self.parse_and()?;
        while self.consume(Token::Or) {
            let rhs = self.parse_and()?;
            lhs = Expr::Or(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, PluralError> {
        let mut lhs = self.parse_eq()?;
        while self.consume(Token::And) {
            let rhs = self.parse_eq()?;
            lhs = Expr::And(Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> Result<Expr, PluralError> {
        let mut lhs = self.parse_rel()?;
        loop {
            if self.consume(Token::Eq) {
                let rhs = self.parse_rel()?;
                lhs = Expr::Eq(Box::new(lhs), Box::new(rhs));
            } else if self.consume(Token::Ne) {
                let rhs = self.parse_rel()?;
                lhs = Expr::Ne(Box::new(lhs), Box::new(rhs));
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> Result<Expr, PluralError> {
        let mut lhs = self.parse_add()?;
        loop {
            if self.consume(Token::Lt) {
                let rhs = self.parse_add()?;
                lhs = Expr::Lt(Box::new(lhs), Box::new(rhs));
            } else if self.consume(Token::Le) {
                let rhs = self.parse_add()?;
                lhs = Expr::Le(Box::new(lhs), Box::new(rhs));
            } else if self.consume(Token::Gt) {
                let rhs = self.parse_add()?;
                lhs = Expr::Gt(Box::new(lhs), Box::new(rhs));
            } else if self.consume(Token::Ge) {
                let rhs = self.parse_add()?;
                lhs = Expr::Ge(Box::new(lhs), Box::new(rhs));
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, PluralError> {
        let mut lhs = self.parse_mul()?;
        loop {
            if self.consume(Token::Plus) {
                let rhs = self.parse_mul()?;
                lhs = Expr::Add(Box::new(lhs), Box::new(rhs));
            } else if self.consume(Token::Minus) {
                let rhs = self.parse_mul()?;
                lhs = Expr::Sub(Box::new(lhs), Box::new(rhs));
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, PluralError> {
        let mut lhs = self.parse_unary()?;
        loop {
            if self.consume(Token::Star) {
                let rhs = self.parse_unary()?;
                lhs = Expr::Mul(Box::new(lhs), Box::new(rhs));
            } else if self.consume(Token::Slash) {
                let rhs = self.parse_unary()?;
                lhs = Expr::Div(Box::new(lhs), Box::new(rhs));
            } else if self.consume(Token::Percent) {
                let rhs = self.parse_unary()?;
                lhs = Expr::Rem(Box::new(lhs), Box::new(rhs));
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, PluralError> {
        self.enter_depth()?;
        let res: Result<Expr, PluralError> = (|| {
            if self.consume(Token::Bang) {
                Ok(Expr::Not(Box::new(self.parse_unary()?)))
            } else if self.consume(Token::Plus) {
                self.parse_unary()
            } else if self.consume(Token::Minus) {
                Ok(Expr::Neg(Box::new(self.parse_unary()?)))
            } else {
                self.parse_primary()
            }
        })();
        self.leave_depth();
        res
    }

    fn parse_primary(&mut self) -> Result<Expr, PluralError> {
        match self.next() {
            Some((Token::Num(v), _)) => Ok(Expr::Num(v)),
            Some((Token::VarN, _)) => Ok(Expr::VarN),
            Some((Token::LParen, _)) => {
                let inner = self.parse_expr()?;
                self.expect(Token::RParen)?;
                Ok(inner)
            }
            Some((tok, pos)) => Err(PluralError::UnexpectedToken {
                pos,
                message: format!("expected primary expression, found {tok:?}"),
            }),
            None => Err(PluralError::UnexpectedEnd),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_germanic_and_cjk_and_french() {
        let en = PluralRule::for_language("en_US");
        assert_eq!(en.nplurals(), 2);
        assert_eq!(en.evaluate(0), 1);
        assert_eq!(en.evaluate(1), 0);
        assert_eq!(en.evaluate(2), 1);

        let zh = PluralRule::for_language("zh_CN");
        assert_eq!(zh.nplurals(), 1);
        assert_eq!(zh.evaluate(0), 0);
        assert_eq!(zh.evaluate(1), 0);
        assert_eq!(zh.evaluate(42), 0);

        let fr = PluralRule::for_language("fr_FR");
        assert_eq!(fr.nplurals(), 2);
        assert_eq!(fr.evaluate(0), 0);
        assert_eq!(fr.evaluate(1), 0);
        assert_eq!(fr.evaluate(2), 1);

        let pt_br = PluralRule::for_language("pt_BR");
        assert_eq!(pt_br.evaluate(0), 0);
        assert_eq!(pt_br.evaluate(1), 0);
        assert_eq!(pt_br.evaluate(2), 1);
    }

    #[test]
    fn evaluates_slavic_and_baltic_rules() {
        // Russian: 3 forms
        let ru = PluralRule::for_language("ru");
        assert_eq!(ru.nplurals(), 3);
        assert_eq!(ru.evaluate(1), 0);
        assert_eq!(ru.evaluate(21), 0);
        assert_eq!(ru.evaluate(2), 1);
        assert_eq!(ru.evaluate(4), 1);
        assert_eq!(ru.evaluate(22), 1);
        assert_eq!(ru.evaluate(0), 2);
        assert_eq!(ru.evaluate(5), 2);
        assert_eq!(ru.evaluate(11), 2);
        assert_eq!(ru.evaluate(12), 2);
        assert_eq!(ru.evaluate(14), 2);
        assert_eq!(ru.evaluate(111), 2);

        // Polish: 3 forms
        let pl = PluralRule::for_language("pl");
        assert_eq!(pl.evaluate(1), 0);
        assert_eq!(pl.evaluate(2), 1);
        assert_eq!(pl.evaluate(4), 1);
        assert_eq!(pl.evaluate(22), 1);
        assert_eq!(pl.evaluate(0), 2);
        assert_eq!(pl.evaluate(5), 2);
        assert_eq!(pl.evaluate(12), 2);
        assert_eq!(pl.evaluate(21), 2);

        // Czech: 3 forms
        let cs = PluralRule::for_language("cs");
        assert_eq!(cs.evaluate(1), 0);
        assert_eq!(cs.evaluate(2), 1);
        assert_eq!(cs.evaluate(4), 1);
        assert_eq!(cs.evaluate(0), 2);
        assert_eq!(cs.evaluate(5), 2);

        // Lithuanian: 3 forms
        let lt = PluralRule::for_language("lt");
        assert_eq!(lt.evaluate(1), 0);
        assert_eq!(lt.evaluate(21), 0);
        assert_eq!(lt.evaluate(2), 1);
        assert_eq!(lt.evaluate(9), 1);
        assert_eq!(lt.evaluate(10), 2);
        assert_eq!(lt.evaluate(11), 2);
        assert_eq!(lt.evaluate(19), 2);

        // Belarusian: 4 forms
        let be = PluralRule::for_language("be");
        assert_eq!(be.nplurals(), 4);
        assert_eq!(be.evaluate(1), 0);
        assert_eq!(be.evaluate(2), 1);
        assert_eq!(be.evaluate(5), 2);
        assert_eq!(be.evaluate(11), 2);
    }

    #[test]
    fn evaluates_arabic_six_form_plural() {
        let ar = PluralRule::parse_header(
            "nplurals=6; plural=n==0 ? 0 : n==1 ? 1 : n==2 ? 2 : n%100>=3 && n%100<=10 ? 3 : n%100>=11 ? 4 : 5;",
        )
        .expect("arabic plural header");
        assert_eq!(ar.nplurals(), 6);
        assert_eq!(ar.evaluate(0), 0);
        assert_eq!(ar.evaluate(1), 1);
        assert_eq!(ar.evaluate(2), 2);
        assert_eq!(ar.evaluate(3), 3);
        assert_eq!(ar.evaluate(10), 3);
        assert_eq!(ar.evaluate(11), 4);
        assert_eq!(ar.evaluate(99), 4);
        assert_eq!(ar.evaluate(100), 5);
        assert_eq!(ar.evaluate(101), 5);
        assert_eq!(ar.evaluate(102), 5);
        assert_eq!(ar.evaluate(103), 3);
        assert_eq!(ar.evaluate(110), 3);
        assert_eq!(ar.evaluate(111), 4);
        assert_eq!(ar.evaluate(200), 5);
    }

    #[test]
    fn safe_against_div_zero_and_deep_nesting() {
        let div_zero = PluralRule::parse(2, "n / 0 + n % 0").expect("valid expr");
        assert_eq!(div_zero.evaluate(5), 0);

        let deeply_nested = format!("{}n{}", "(".repeat(100), ")".repeat(100));
        assert_eq!(
            PluralRule::parse(2, &deeply_nested),
            Err(PluralError::MaxDepthExceeded)
        );
    }
}
