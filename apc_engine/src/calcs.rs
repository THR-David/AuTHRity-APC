// src/calcs.rs
//! Safe, deterministic Pre-Solve & Post-Solve declarative calculation engine shared by
//! `apc_engine` (live OPC UA runtime) and `model_studio` (Configuration dry-run & Dynamic Simulator).
//!
//! Supported expression syntax:
//! - Numbers (`42`, `3.14`, `1e-3`), booleans (`true`, `false`), parentheses `(...)`
//! - Variable references: `Tag:Field` (e.g. `FI_FEED_PV:PV`, `UE:FeedRatio`, `Perm:UNIT_PERM`,
//!   `Calc:Temp`, `SYS:ObjectiveFunction`), bare `Tag`, or bracketed `[Tag:Field]`
//! - Operators (standard precedence):
//!   - Unary: `-x`, `+x`, `!x`
//!   - Power (right-associative): `a ^ b`
//!   - Multiplicative: `*`, `/`, `%`
//!   - Additive: `+`, `-`
//!   - Comparisons: `<`, `<=`, `>`, `>=`, `==`, `!=`
//!   - Logical: `&&`, `||`
//! - Built-in functions (case-insensitive):
//!   - `if(cond, then_val, else_val)`
//!   - `min(a, b, ...)`, `max(a, b, ...)`, `clamp(x, lo, hi)`
//!   - `abs(x)`, `sqrt(x)`, `exp(x)`, `ln(x)`, `log(x)`, `log10(x)`, `pow(a, b)`
//!   - `round(x)`, `floor(x)`, `ceil(x)`, `sign(x)`, `isnan(x)`
//!   - `prev()` or `prev(default_val)` — previous scan's valid evaluated result for this rule

use crate::config::{CalcPhase, CalcRule, CalcTargetKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

// --- TOKENIZER & AST ---

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Ident(String),
    LParen,
    RParen,
    Comma,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Bang,
    Lt,
    Le,
    Gt,
    Ge,
    EqEq,
    Ne,
    AndAnd,
    OrOr,
}

#[derive(Debug, Clone)]
enum Expr {
    Num(f64),
    Var(String),
    Unary { op: UnaryOp, rhs: Box<Expr> },
    Binary { op: BinOp, lhs: Box<Expr>, rhs: Box<Expr> },
    Call { func: String, args: Vec<Expr> },
}

#[derive(Debug, Clone, Copy)]
enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::new();

    while i < len {
        let ch = bytes[i] as char;
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Bracketed variable name: `[Tag:Field]`
        if ch == '[' {
            i += 1;
            let start = i;
            while i < len && bytes[i] as char != ']' {
                i += 1;
            }
            if i >= len {
                return Err("Unclosed '[' in variable reference".to_string());
            }
            let sym = input[start..i].trim();
            if sym.is_empty() {
                return Err("Empty '[]' variable reference".to_string());
            }
            out.push(Token::Ident(sym.to_string()));
            i += 1;
            continue;
        }

        // Number literal (supports decimals & scientific notation like `1.5e-3`)
        if ch.is_ascii_digit() || (ch == '.' && i + 1 < len && (bytes[i + 1] as char).is_ascii_digit())
        {
            let start = i;
            while i < len && (bytes[i] as char).is_ascii_digit() {
                i += 1;
            }
            if i < len && bytes[i] as char == '.' {
                i += 1;
                while i < len && (bytes[i] as char).is_ascii_digit() {
                    i += 1;
                }
            }
            if i < len && matches!(bytes[i] as char, 'e' | 'E') {
                let exp_pos = i;
                i += 1;
                if i < len && matches!(bytes[i] as char, '+' | '-') {
                    i += 1;
                }
                let digits_start = i;
                while i < len && (bytes[i] as char).is_ascii_digit() {
                    i += 1;
                }
                if i == digits_start {
                    i = exp_pos;
                }
            }
            let slice = &input[start..i];
            let val = slice
                .parse::<f64>()
                .map_err(|_| format!("Invalid number '{}'", slice))?;
            out.push(Token::Number(val));
            continue;
        }

        // Identifier / tag:field reference (allows letters, digits, `_`, `:`, `.`)
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < len {
                let c = bytes[i] as char;
                if c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.') {
                    i += 1;
                } else {
                    break;
                }
            }
            let sym = &input[start..i];
            if sym.eq_ignore_ascii_case("true") {
                out.push(Token::Number(1.0));
            } else if sym.eq_ignore_ascii_case("false") {
                out.push(Token::Number(0.0));
            } else if sym.eq_ignore_ascii_case("and") {
                out.push(Token::AndAnd);
            } else if sym.eq_ignore_ascii_case("or") {
                out.push(Token::OrOr);
            } else if sym.eq_ignore_ascii_case("not") {
                out.push(Token::Bang);
            } else {
                out.push(Token::Ident(sym.to_string()));
            }
            continue;
        }

        // Two-character operators
        if i + 1 < len {
            let two = &input[i..i + 2];
            let tok = match two {
                "<=" => Some(Token::Le),
                ">=" => Some(Token::Ge),
                "==" => Some(Token::EqEq),
                "!=" => Some(Token::Ne),
                "&&" => Some(Token::AndAnd),
                "||" => Some(Token::OrOr),
                "**" => Some(Token::Caret),
                _ => None,
            };
            if let Some(t) = tok {
                out.push(t);
                i += 2;
                continue;
            }
        }

        let single = match ch {
            '(' => Token::LParen,
            ')' => Token::RParen,
            ',' => Token::Comma,
            '+' => Token::Plus,
            '-' => Token::Minus,
            '*' => Token::Star,
            '/' => Token::Slash,
            '%' => Token::Percent,
            '^' => Token::Caret,
            '!' => Token::Bang,
            '<' => Token::Lt,
            '>' => Token::Gt,
            '=' => Token::EqEq,
            _ => return Err(format!("Unexpected character '{}' at position {}", ch, i)),
        };
        out.push(single);
        i += 1;
    }

    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        if self.pos < self.tokens.len() {
            let t = self.tokens[self.pos].clone();
            self.pos += 1;
            Some(t)
        } else {
            None
        }
    }

    fn parse_expr(&mut self) -> Result<Expr, String> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_and()?;
        while matches!(self.peek(), Some(Token::OrOr)) {
            self.next();
            let rhs = self.parse_and()?;
            lhs = Expr::Binary {
                op: BinOp::Or,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_cmp()?;
        while matches!(self.peek(), Some(Token::AndAnd)) {
            self.next();
            let rhs = self.parse_cmp()?;
            lhs = Expr::Binary {
                op: BinOp::And,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_cmp(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_add()?;
        loop {
            let op = match self.peek() {
                Some(Token::Lt) => BinOp::Lt,
                Some(Token::Le) => BinOp::Le,
                Some(Token::Gt) => BinOp::Gt,
                Some(Token::Ge) => BinOp::Ge,
                Some(Token::EqEq) => BinOp::Eq,
                Some(Token::Ne) => BinOp::Ne,
                _ => break,
            };
            self.next();
            let rhs = self.parse_add()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_mul()?;
        loop {
            let op = match self.peek() {
                Some(Token::Plus) => BinOp::Add,
                Some(Token::Minus) => BinOp::Sub,
                _ => break,
            };
            self.next();
            let rhs = self.parse_mul()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<Expr, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.peek() {
                Some(Token::Star) => BinOp::Mul,
                Some(Token::Slash) => BinOp::Div,
                Some(Token::Percent) => BinOp::Rem,
                _ => break,
            };
            self.next();
            let rhs = self.parse_unary()?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, String> {
        match self.peek() {
            Some(Token::Plus) => {
                self.next();
                self.parse_unary()
            }
            Some(Token::Minus) => {
                self.next();
                let rhs = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Neg,
                    rhs: Box::new(rhs),
                })
            }
            Some(Token::Bang) => {
                self.next();
                let rhs = self.parse_unary()?;
                Ok(Expr::Unary {
                    op: UnaryOp::Not,
                    rhs: Box::new(rhs),
                })
            }
            _ => self.parse_pow(),
        }
    }

    fn parse_pow(&mut self) -> Result<Expr, String> {
        let lhs = self.parse_primary()?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            // Right-associative power: 2^3^2 = 2^(3^2)
            let rhs = self.parse_unary()?;
            Ok(Expr::Binary {
                op: BinOp::Pow,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            })
        } else {
            Ok(lhs)
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Token::Number(n)) => Ok(Expr::Num(n)),
            Some(Token::Ident(name)) => {
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.next(); // consume '('
                    let mut args = Vec::new();
                    if !matches!(self.peek(), Some(Token::RParen)) {
                        loop {
                            args.push(self.parse_expr()?);
                            if matches!(self.peek(), Some(Token::Comma)) {
                                self.next();
                            } else {
                                break;
                            }
                        }
                    }
                    if !matches!(self.next(), Some(Token::RParen)) {
                        return Err(format!("Missing ')' in call to {}()", name));
                    }
                    Ok(Expr::Call {
                        func: name.to_ascii_lowercase(),
                        args,
                    })
                } else {
                    Ok(Expr::Var(name))
                }
            }
            Some(Token::LParen) => {
                let inner = self.parse_expr()?;
                if !matches!(self.next(), Some(Token::RParen)) {
                    return Err("Missing closing ')'".to_string());
                }
                Ok(inner)
            }
            Some(other) => Err(format!("Unexpected token {:?}", other)),
            None => Err("Unexpected end of expression".to_string()),
        }
    }
}

fn parse_expression(src: &str) -> Result<Expr, String> {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return Err("Empty expression".to_string());
    }
    let tokens = tokenize(trimmed)?;
    let mut parser = Parser::new(tokens);
    let ast = parser.parse_expr()?;
    if parser.pos < parser.tokens.len() {
        return Err(format!(
            "Unexpected trailing token {:?}",
            parser.tokens[parser.pos]
        ));
    }
    Ok(ast)
}

fn collect_vars(expr: &Expr, out: &mut BTreeSet<String>) {
    match expr {
        Expr::Num(_) => {}
        Expr::Var(v) => {
            out.insert(v.clone());
        }
        Expr::Unary { rhs, .. } => collect_vars(rhs, out),
        Expr::Binary { lhs, rhs, .. } => {
            collect_vars(lhs, out);
            collect_vars(rhs, out);
        }
        Expr::Call { args, .. } => {
            for a in args {
                collect_vars(a, out);
            }
        }
    }
}

/// Validate an expression's syntax and return the sorted unique list of variable symbols it references.
#[allow(dead_code)]
pub fn validate_expression(src: &str) -> Result<Vec<String>, String> {
    let ast = parse_expression(src)?;
    let mut vars = BTreeSet::new();
    collect_vars(&ast, &mut vars);
    Ok(vars.into_iter().collect())
}

// --- EVALUATION CONTEXT & ENGINE ---

#[derive(Debug, Clone, Default)]
pub struct CalcContext {
    exact: HashMap<String, f64>,
    lower: HashMap<String, f64>,
}

impl CalcContext {
    pub fn insert(&mut self, key: impl Into<String>, value: f64) {
        if !value.is_finite() {
            return;
        }
        let k = key.into();
        let low = k.to_ascii_lowercase();
        self.exact.insert(k, value);
        self.lower.insert(low, value);
    }

    pub fn insert_tag_field(&mut self, tag: &str, field: &str, value: f64) {
        if !value.is_finite() {
            return;
        }
        self.insert(format!("{}:{}", tag, field), value);
        // Also provide shorthand bare tag name for primary measurement (`PV`, `SP`, or `Value`)
        if matches!(field, "PV" | "Value") || (field == "SP" && !self.exact.contains_key(tag)) {
            self.insert(tag.to_string(), value);
        }
    }

    pub fn get(&self, symbol: &str) -> Option<f64> {
        if let Some(&v) = self.exact.get(symbol) {
            return Some(v);
        }
        let low = symbol.to_ascii_lowercase();
        if let Some(&v) = self.lower.get(&low) {
            return Some(v);
        }
        None
    }
}

fn eval_ast(expr: &Expr, ctx: &CalcContext, prev_val: Option<f64>) -> Result<f64, String> {
    match expr {
        Expr::Num(n) => Ok(*n),
        Expr::Var(sym) => ctx
            .get(sym)
            .ok_or_else(|| format!("Unknown or bad variable '{}'", sym)),
        Expr::Unary { op, rhs } => {
            let v = eval_ast(rhs, ctx, prev_val)?;
            Ok(match op {
                UnaryOp::Neg => -v,
                UnaryOp::Not => if v.abs() <= 1e-12 { 1.0 } else { 0.0 },
            })
        }
        Expr::Binary { op, lhs, rhs } => {
            // Short-circuit logical operators
            if matches!(op, BinOp::And) {
                let l = eval_ast(lhs, ctx, prev_val)?;
                if l.abs() <= 1e-12 {
                    return Ok(0.0);
                }
                let r = eval_ast(rhs, ctx, prev_val)?;
                return Ok(if r.abs() > 1e-12 { 1.0 } else { 0.0 });
            }
            if matches!(op, BinOp::Or) {
                let l = eval_ast(lhs, ctx, prev_val)?;
                if l.abs() > 1e-12 {
                    return Ok(1.0);
                }
                let r = eval_ast(rhs, ctx, prev_val)?;
                return Ok(if r.abs() > 1e-12 { 1.0 } else { 0.0 });
            }

            let l = eval_ast(lhs, ctx, prev_val)?;
            let r = eval_ast(rhs, ctx, prev_val)?;
            let res = match op {
                BinOp::Add => l + r,
                BinOp::Sub => l - r,
                BinOp::Mul => l * r,
                BinOp::Div => {
                    if r.abs() < 1e-15 {
                        return Err("Division by zero".to_string());
                    }
                    l / r
                }
                BinOp::Rem => {
                    if r.abs() < 1e-15 {
                        return Err("Modulo by zero".to_string());
                    }
                    l % r
                }
                BinOp::Pow => l.powf(r),
                BinOp::Lt => if l < r { 1.0 } else { 0.0 },
                BinOp::Le => if l <= r { 1.0 } else { 0.0 },
                BinOp::Gt => if l > r { 1.0 } else { 0.0 },
                BinOp::Ge => if l >= r { 1.0 } else { 0.0 },
                BinOp::Eq => if (l - r).abs() <= 1e-9 { 1.0 } else { 0.0 },
                BinOp::Ne => if (l - r).abs() > 1e-9 { 1.0 } else { 0.0 },
                BinOp::And | BinOp::Or => unreachable!(),
            };
            if res.is_finite() {
                Ok(res)
            } else {
                Err("Non-finite arithmetic result (NaN/Inf)".to_string())
            }
        }
        Expr::Call { func, args } => eval_call(func, args, ctx, prev_val),
    }
}

fn eval_call(
    func: &str,
    args: &[Expr],
    ctx: &CalcContext,
    prev_val: Option<f64>,
) -> Result<f64, String> {
    match func {
        "if" => {
            if args.len() != 3 {
                return Err("if(cond, then, else) requires 3 arguments".to_string());
            }
            let cond = eval_ast(&args[0], ctx, prev_val)?;
            if cond.abs() > 1e-12 {
                eval_ast(&args[1], ctx, prev_val)
            } else {
                eval_ast(&args[2], ctx, prev_val)
            }
        }
        "prev" => {
            if args.len() > 1 {
                return Err("prev([default]) accepts 0 or 1 argument".to_string());
            }
            if let Some(p) = prev_val {
                Ok(p)
            } else if let Some(def) = args.first() {
                eval_ast(def, ctx, prev_val)
            } else {
                Ok(0.0)
            }
        }
        "isnan" | "bad" => {
            if args.len() != 1 {
                return Err(format!("{}(x) requires 1 argument", func));
            }
            match eval_ast(&args[0], ctx, prev_val) {
                Ok(v) if v.is_finite() => Ok(0.0),
                _ => Ok(1.0),
            }
        }
        "min" => {
            if args.is_empty() {
                return Err("min(...) requires at least 1 argument".to_string());
            }
            let mut best = f64::INFINITY;
            for a in args {
                best = best.min(eval_ast(a, ctx, prev_val)?);
            }
            Ok(best)
        }
        "max" => {
            if args.is_empty() {
                return Err("max(...) requires at least 1 argument".to_string());
            }
            let mut best = f64::NEG_INFINITY;
            for a in args {
                best = best.max(eval_ast(a, ctx, prev_val)?);
            }
            Ok(best)
        }
        "clamp" => {
            if args.len() != 3 {
                return Err("clamp(x, lo, hi) requires 3 arguments".to_string());
            }
            let x = eval_ast(&args[0], ctx, prev_val)?;
            let lo = eval_ast(&args[1], ctx, prev_val)?;
            let hi = eval_ast(&args[2], ctx, prev_val)?;
            let (a, b) = if lo <= hi { (lo, hi) } else { (hi, lo) };
            Ok(x.clamp(a, b))
        }
        "abs" | "sqrt" | "exp" | "ln" | "log" | "log10" | "round" | "floor" | "ceil" | "sign" => {
            if args.len() != 1 {
                return Err(format!("{}(x) requires 1 argument", func));
            }
            let x = eval_ast(&args[0], ctx, prev_val)?;
            let res = match func {
                "abs" => x.abs(),
                "sqrt" => {
                    if x < 0.0 {
                        return Err("sqrt() domain error (x < 0)".to_string());
                    }
                    x.sqrt()
                }
                "exp" => x.exp(),
                "ln" | "log" => {
                    if x <= 0.0 {
                        return Err("ln() domain error (x <= 0)".to_string());
                    }
                    x.ln()
                }
                "log10" => {
                    if x <= 0.0 {
                        return Err("log10() domain error (x <= 0)".to_string());
                    }
                    x.log10()
                }
                "round" => x.round(),
                "floor" => x.floor(),
                "ceil" => x.ceil(),
                "sign" => if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 },
                _ => unreachable!(),
            };
            if res.is_finite() {
                Ok(res)
            } else {
                Err(format!("{}() produced non-finite value", func))
            }
        }
        "pow" => {
            if args.len() != 2 {
                return Err("pow(a, b) requires 2 arguments".to_string());
            }
            let a = eval_ast(&args[0], ctx, prev_val)?;
            let b = eval_ast(&args[1], ctx, prev_val)?;
            let res = a.powf(b);
            if res.is_finite() {
                Ok(res)
            } else {
                Err("pow() produced non-finite value".to_string())
            }
        }
        _ => Err(format!("Unknown function '{}()'", func)),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalcRuleStatus {
    pub seq: u32,
    pub name: String,
    pub phase: String,
    pub target: String,
    pub enabled: bool,
    pub ok: bool,
    pub value: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CalcAssignment {
    pub target_kind: CalcTargetKind,
    pub target_tag: String,
    pub value: f64,
}

#[derive(Debug, Clone, Default)]
pub struct CalcPhaseResult {
    pub assignments: Vec<CalcAssignment>,
    #[allow(dead_code)]
    pub statuses: Vec<CalcRuleStatus>,
}

struct CompiledRule {
    rule: CalcRule,
    compiled: Result<Expr, String>,
    prev_val: Option<f64>,
}

pub struct CalcEngine {
    rules: Vec<CompiledRule>,
    last_statuses: Vec<CalcRuleStatus>,
}

impl CalcEngine {
    pub fn new(mut rules: Vec<CalcRule>) -> Self {
        rules.sort_by_key(|r| r.seq);
        let compiled_rules = rules
            .into_iter()
            .map(|rule| {
                let compiled = parse_expression(&rule.expression);
                CompiledRule {
                    rule,
                    compiled,
                    prev_val: None,
                }
            })
            .collect();
        Self {
            rules: compiled_rules,
            last_statuses: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    #[allow(dead_code)]
    pub fn reset_memory(&mut self) {
        for r in &mut self.rules {
            r.prev_val = None;
        }
        self.last_statuses.clear();
    }

    /// Evaluate all rules belonging to `phase` in ascending `seq` order.
    /// Every successful result is immediately injected back into `ctx` (both as its target
    /// `Tag:Field` / `Calc:Name` and bare scratch name) so later rules can chain off earlier ones.
    pub fn evaluate_phase(&mut self, phase: CalcPhase, ctx: &mut CalcContext) -> CalcPhaseResult {
        let mut assignments = Vec::new();
        let mut statuses = Vec::new();

        for cr in &mut self.rules {
            if cr.rule.phase != phase {
                continue;
            }
            let target_disp = cr.rule.target_display();
            if !cr.rule.enabled {
                statuses.push(CalcRuleStatus {
                    seq: cr.rule.seq,
                    name: cr.rule.name.clone(),
                    phase: phase.label().to_string(),
                    target: target_disp,
                    enabled: false,
                    ok: true,
                    value: None,
                    error: None,
                });
                continue;
            }

            let eval_res = match &cr.compiled {
                Ok(ast) => eval_ast(ast, ctx, cr.prev_val),
                Err(parse_err) => Err(parse_err.clone()),
            };

            match eval_res {
                Ok(val) if val.is_finite() => {
                    cr.prev_val = Some(val);
                    let clean_tag = cr.rule.clean_target_tag();
                    if !clean_tag.is_empty() {
                        // Feed computed result back into context for downstream rules
                        ctx.insert(target_disp.clone(), val);
                        if cr.rule.target_kind == CalcTargetKind::Scratch {
                            ctx.insert(clean_tag.clone(), val);
                        } else if cr.rule.target_kind == CalcTargetKind::CvPv {
                            ctx.insert(clean_tag.clone(), val);
                        }
                        assignments.push(CalcAssignment {
                            target_kind: cr.rule.target_kind,
                            target_tag: clean_tag,
                            value: val,
                        });
                    }
                    statuses.push(CalcRuleStatus {
                        seq: cr.rule.seq,
                        name: cr.rule.name.clone(),
                        phase: phase.label().to_string(),
                        target: target_disp,
                        enabled: true,
                        ok: true,
                        value: Some(val),
                        error: None,
                    });
                }
                Ok(_) => {
                    statuses.push(CalcRuleStatus {
                        seq: cr.rule.seq,
                        name: cr.rule.name.clone(),
                        phase: phase.label().to_string(),
                        target: target_disp,
                        enabled: true,
                        ok: false,
                        value: None,
                        error: Some("Result is non-finite (NaN/Inf)".to_string()),
                    });
                }
                Err(err) => {
                    statuses.push(CalcRuleStatus {
                        seq: cr.rule.seq,
                        name: cr.rule.name.clone(),
                        phase: phase.label().to_string(),
                        target: target_disp,
                        enabled: true,
                        ok: false,
                        value: None,
                        error: Some(err),
                    });
                }
            }
        }

        // Keep combined status ledger across PreSolve + PostSolve for OPC UA / HMI diagnostics
        let phase_label = phase.label();
        self.last_statuses.retain(|s| s.phase != phase_label);
        self.last_statuses.extend(statuses.clone());
        self.last_statuses.sort_by_key(|s| (if s.phase == "Pre-Solve" { 0 } else { 1 }, s.seq));

        CalcPhaseResult {
            assignments,
            statuses,
        }
    }

    #[allow(dead_code)]
    pub fn all_statuses(&self) -> &[CalcRuleStatus] {
        &self.last_statuses
    }

    pub fn statuses_json(&self) -> String {
        serde_json::to_string(&self.last_statuses).unwrap_or_else(|_| "[]".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expression_precedence_functions_and_conditionals() {
        let mut ctx = CalcContext::default();
        ctx.insert_tag_field("FI_FEED_PV", "PV", 100.0);
        ctx.insert("UE:RefluxRatio", 1.6);
        ctx.insert("UE:HighMode", 1.0);

        let rules = vec![
            CalcRule {
                seq: 10,
                enabled: true,
                name: "Reflux_Hi_Calc".into(),
                phase: CalcPhase::PreSolve,
                target_kind: CalcTargetKind::MvHighLimit,
                target_tag: "FC_REFLUX_SP".into(),
                expression: "clamp(FI_FEED_PV:PV * UE:RefluxRatio, 80, 175)".into(),
                description: String::new(),
            },
            CalcRule {
                seq: 20,
                enabled: true,
                name: "Dynamic_LP_Cost".into(),
                phase: CalcPhase::PreSolve,
                target_kind: CalcTargetKind::MvLpCost,
                target_tag: "FC_FEED_SP".into(),
                expression: "if(UE:HighMode > 0.5 && FI_FEED_PV:PV >= 90, -25.0, -5.0)".into(),
                description: String::new(),
            },
            CalcRule {
                seq: 30,
                enabled: true,
                name: "Power_Precedence".into(),
                phase: CalcPhase::PreSolve,
                target_kind: CalcTargetKind::Scratch,
                target_tag: "PowCheck".into(),
                expression: "2 + 3 * 2 ^ 3".into(),
                description: String::new(),
            },
        ];

        let mut eng = CalcEngine::new(rules);
        let out = eng.evaluate_phase(CalcPhase::PreSolve, &mut ctx);
        assert_eq!(out.assignments.len(), 3);
        assert!((out.assignments[0].value - 160.0).abs() < 1e-9);
        assert!((out.assignments[1].value - (-25.0)).abs() < 1e-9);
        assert!((out.assignments[2].value - 26.0).abs() < 1e-9);
    }

    #[test]
    fn chained_scratch_prev_filter_and_error_containment() {
        let rules = vec![
            CalcRule {
                seq: 10,
                enabled: true,
                name: "Filtered_Feed".into(),
                phase: CalcPhase::PreSolve,
                target_kind: CalcTargetKind::Scratch,
                target_tag: "FeedFilt".into(),
                expression: "0.5 * FI_FEED_PV:PV + 0.5 * prev(FI_FEED_PV:PV)".into(),
                description: String::new(),
            },
            CalcRule {
                seq: 20,
                enabled: true,
                name: "Broken_DivZero".into(),
                phase: CalcPhase::PreSolve,
                target_kind: CalcTargetKind::Scratch,
                target_tag: "BadOut".into(),
                expression: "100 / (1 - 1)".into(),
                description: String::new(),
            },
            CalcRule {
                seq: 30,
                enabled: true,
                name: "Downstream_Chain".into(),
                phase: CalcPhase::PreSolve,
                target_kind: CalcTargetKind::CvPv,
                target_tag: "PCT_Calc".into(),
                expression: "Calc:FeedFilt * 2.0".into(),
                description: String::new(),
            },
        ];

        let mut eng = CalcEngine::new(rules);

        // Scan 1: Feed = 100 -> FeedFilt = 100, BadOut fails safely, PCT_Calc = 200
        let mut ctx1 = CalcContext::default();
        ctx1.insert_tag_field("FI_FEED_PV", "PV", 100.0);
        let r1 = eng.evaluate_phase(CalcPhase::PreSolve, &mut ctx1);
        assert_eq!(r1.assignments.len(), 2);
        assert!((r1.assignments[0].value - 100.0).abs() < 1e-9);
        assert!((r1.assignments[1].value - 200.0).abs() < 1e-9);
        assert!(!r1.statuses[1].ok);

        // Scan 2: Feed steps to 120 -> FeedFilt = 0.5*120 + 0.5*100 = 110, PCT_Calc = 220
        let mut ctx2 = CalcContext::default();
        ctx2.insert_tag_field("FI_FEED_PV", "PV", 120.0);
        let r2 = eng.evaluate_phase(CalcPhase::PreSolve, &mut ctx2);
        assert!((r2.assignments[0].value - 110.0).abs() < 1e-9);
        assert!((r2.assignments[1].value - 220.0).abs() < 1e-9);
    }
}
