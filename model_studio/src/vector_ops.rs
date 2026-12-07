// src/vector_ops.rs
//
// Extensible Vector Math & Signal Processing Engine for AuTHRity Model Studio.
//
// Supports:
//   • Vector references by `[Tag:Name]` (handles OPC UA colons/spaces) or bare identifiers
//   • Arithmetic & precedence: +, -, *, /, ^, unary -, parentheses
//   • Extensible function registry — add new math or signal transforms in `eval_function()`
//     and document them in `REGISTERED_FUNCTIONS`.

use anyhow::{anyhow, Result};
use std::collections::HashMap;

pub struct FunctionDoc {
    pub signature: &'static str,
    pub description: &'static str,
    pub template: &'static str,
}

/// Registered functions exposed in the Vector Formula Builder UI.
/// To add a new math/signal operation, add an entry here and a match arm in `eval_function()`.
pub const REGISTERED_FUNCTIONS: &[FunctionDoc] = &[
    FunctionDoc { signature: "ln(x)", description: "Natural logarithm (clamped > 1e-12)", template: "ln([Tag])" },
    FunctionDoc { signature: "log10(x)", description: "Base-10 logarithm (clamped > 1e-12)", template: "log10([Tag])" },
    FunctionDoc { signature: "exp(x)", description: "Exponential e^x", template: "exp([Tag])" },
    FunctionDoc { signature: "abs(x)", description: "Absolute value", template: "abs([Tag])" },
    FunctionDoc { signature: "sqrt(x)", description: "Square root (clamped >= 0)", template: "sqrt([Tag])" },
    FunctionDoc { signature: "clamp(x, lo, hi)", description: "Clamp values into [lo, hi]", template: "clamp([Tag], 0, 100)" },
    FunctionDoc { signature: "min(a, b)", description: "Element-wise minimum", template: "min([A], [B])" },
    FunctionDoc { signature: "max(a, b)", description: "Element-wise maximum", template: "max([A], [B])" },
    FunctionDoc { signature: "ema(x, alpha)", description: "1st-order exponential filter (alpha in 0..1)", template: "ema([Tag], 0.25)" },
    FunctionDoc { signature: "ma(x, n)", description: "Causal moving average over n samples", template: "ma([Tag], 5)" },
    FunctionDoc { signature: "despike(x, k)", description: "Rolling median despike (threshold k * MAD)", template: "despike([Tag], 3.5)" },
    FunctionDoc { signature: "delay(x, steps)", description: "Delay (shift right) by N samples", template: "delay([Tag], 2)" },
    FunctionDoc { signature: "lead(x, steps)", description: "Lead (shift left) by N samples", template: "lead([Tag], 2)" },
    FunctionDoc { signature: "diff(x)", description: "First difference x[k] - x[k-1]", template: "diff([Tag])" },
    FunctionDoc { signature: "norm(x)", description: "Normalize to zero-mean, unit-std", template: "norm([Tag])" },
];

#[derive(Debug, Clone)]
pub struct VectorStats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub std: f64,
    #[allow(dead_code)]
    pub pct_flat: f64, // Percentage of consecutive samples with zero change (detects frozen/stale tags)
    #[allow(dead_code)]
    pub bad_count: usize,
}

pub fn compute_stats(values: &[f64]) -> VectorStats {
    if values.is_empty() {
        return VectorStats {
            min: 0.0,
            max: 0.0,
            mean: 0.0,
            std: 0.0,
            pct_flat: 100.0,
            bad_count: 0,
        };
    }

    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut sum = 0.0;
    let mut valid = 0usize;
    let mut bad_count = 0usize;
    let mut flat_count = 0usize;

    for (i, &v) in values.iter().enumerate() {
        if v.is_finite() {
            min = min.min(v);
            max = max.max(v);
            sum += v;
            valid += 1;
            if i > 0 && values[i - 1].is_finite() && (v - values[i - 1]).abs() < 1e-12 {
                flat_count += 1;
            }
        } else {
            bad_count += 1;
        }
    }

    if valid == 0 {
        return VectorStats {
            min: 0.0,
            max: 0.0,
            mean: 0.0,
            std: 0.0,
            pct_flat: 100.0,
            bad_count,
        };
    }

    let mean = sum / (valid as f64);
    let var = values
        .iter()
        .filter(|v| v.is_finite())
        .map(|&v| (v - mean).powi(2))
        .sum::<f64>()
        / (valid as f64);
    let pct_flat = if values.len() > 1 {
        100.0 * (flat_count as f64) / ((values.len() - 1) as f64)
    } else {
        0.0
    };

    VectorStats {
        min,
        max,
        mean,
        std: var.sqrt(),
        pct_flat,
        bad_count,
    }
}

/// Extract unique bare variable identifiers from a formula like `a - b` or `ema(a, b)`,
/// ignoring function names followed by `(` and bracketed `[Tag]` references.
pub fn extract_formula_variables(expr: &str) -> Vec<String> {
    let chars: Vec<char> = expr.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut vars = Vec::new();

    while i < n {
        let ch = chars[i];
        if ch == '[' {
            i += 1;
            while i < n && chars[i] != ']' {
                i += 1;
            }
            if i < n {
                i += 1;
            }
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            i += 1;
            while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            let mut look = i;
            while look < n && chars[look].is_whitespace() {
                look += 1;
            }
            let is_func_call = look < n && chars[look] == '(';
            if !is_func_call && !vars.contains(&ident) {
                vars.push(ident);
            }
            continue;
        }
        i += 1;
    }
    vars
}

/// Substitute bound variable identifiers (`a` -> `[TC_REBOIL_PV]` or `273.15`) in a formula string,
/// preserving function calls and existing `[Tag]` references.
pub fn substitute_formula_bindings(expr: &str, bindings: &[(String, String)]) -> String {
    let chars: Vec<char> = expr.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut out = String::with_capacity(expr.len() + 32);

    while i < n {
        let ch = chars[i];
        if ch == '[' {
            out.push('[');
            i += 1;
            while i < n && chars[i] != ']' {
                out.push(chars[i]);
                i += 1;
            }
            if i < n {
                out.push(']');
                i += 1;
            }
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            i += 1;
            while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            let mut look = i;
            while look < n && chars[look].is_whitespace() {
                look += 1;
            }
            let is_func_call = look < n && chars[look] == '(';
            if !is_func_call {
                if let Some((_, repl)) = bindings.iter().find(|(k, _)| k == &ident) {
                    out.push_str(repl);
                    continue;
                }
            }
            out.push_str(&ident);
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Evaluate a formula string against a map of named vectors (all of length `n_rows`).
pub fn evaluate_formula(
    expr: &str,
    vectors: &HashMap<String, Vec<f64>>,
    n_rows: usize,
) -> Result<Vec<f64>> {
    if n_rows == 0 {
        return Err(anyhow!("Cannot evaluate formula on empty dataset"));
    }
    let tokens = tokenize(expr)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        vectors,
        n_rows,
    };
    let result = parser.parse_expr()?;
    if parser.pos < parser.tokens.len() {
        return Err(anyhow!(
            "Unexpected trailing token: {:?}",
            parser.tokens[parser.pos]
        ));
    }
    Ok(result.into_vec(n_rows))
}

#[derive(Debug, Clone)]
enum Value {
    Scalar(f64),
    Vector(Vec<f64>),
}

impl Value {
    fn into_vec(self, n: usize) -> Vec<f64> {
        match self {
            Value::Scalar(s) => vec![s; n],
            Value::Vector(v) => v,
        }
    }

    fn as_scalar(&self) -> Result<f64> {
        match self {
            Value::Scalar(s) => Ok(*s),
            Value::Vector(v) => v
                .first()
                .copied()
                .ok_or_else(|| anyhow!("Expected scalar argument")),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Ident(String),
    BracketTag(String),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    LParen,
    RParen,
    Comma,
}

fn tokenize(input: &str) -> Result<Vec<Token>> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '+' => { tokens.push(Token::Plus); i += 1; }
            '-' => { tokens.push(Token::Minus); i += 1; }
            '*' => { tokens.push(Token::Star); i += 1; }
            '/' => { tokens.push(Token::Slash); i += 1; }
            '^' => { tokens.push(Token::Caret); i += 1; }
            '(' => { tokens.push(Token::LParen); i += 1; }
            ')' => { tokens.push(Token::RParen); i += 1; }
            ',' => { tokens.push(Token::Comma); i += 1; }
            '[' => {
                i += 1;
                let start = i;
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                if i >= chars.len() {
                    return Err(anyhow!("Unclosed '[' in vector reference"));
                }
                let tag: String = chars[start..i].iter().collect();
                tokens.push(Token::BracketTag(tag.trim().to_string()));
                i += 1;
            }
            c if c.is_ascii_digit() || c == '.' => {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_ascii_digit()
                        || chars[i] == '.'
                        || chars[i] == 'e'
                        || chars[i] == 'E'
                        || ((chars[i] == '+' || chars[i] == '-')
                            && i > start
                            && (chars[i - 1] == 'e' || chars[i - 1] == 'E')))
                {
                    i += 1;
                }
                let num_str: String = chars[start..i].iter().collect();
                let val: f64 = num_str
                    .parse()
                    .map_err(|_| anyhow!("Invalid number '{}'", num_str))?;
                tokens.push(Token::Number(val));
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == ':')
                {
                    i += 1;
                }
                let ident: String = chars[start..i].iter().collect();
                tokens.push(Token::Ident(ident));
            }
            other => return Err(anyhow!("Unexpected character '{}' in formula", other)),
        }
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    vectors: &'a HashMap<String, Vec<f64>>,
    n_rows: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn parse_expr(&mut self) -> Result<Value> {
        let mut left = self.parse_term()?;
        while let Some(op) = self.peek().cloned() {
            match op {
                Token::Plus => {
                    self.next();
                    let right = self.parse_term()?;
                    left = apply_binary(left, right, self.n_rows, |a, b| a + b);
                }
                Token::Minus => {
                    self.next();
                    let right = self.parse_term()?;
                    left = apply_binary(left, right, self.n_rows, |a, b| a - b);
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_term(&mut self) -> Result<Value> {
        let mut left = self.parse_power()?;
        while let Some(op) = self.peek().cloned() {
            match op {
                Token::Star => {
                    self.next();
                    let right = self.parse_power()?;
                    left = apply_binary(left, right, self.n_rows, |a, b| a * b);
                }
                Token::Slash => {
                    self.next();
                    let right = self.parse_power()?;
                    left = apply_binary(left, right, self.n_rows, |a, b| {
                        if b.abs() < 1e-12 { 0.0 } else { a / b }
                    });
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_power(&mut self) -> Result<Value> {
        let base = self.parse_unary()?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            let exp = self.parse_power()?;
            Ok(apply_binary(base, exp, self.n_rows, |a, b| a.powf(b)))
        } else {
            Ok(base)
        }
    }

    fn parse_unary(&mut self) -> Result<Value> {
        match self.peek() {
            Some(Token::Minus) => {
                self.next();
                let val = self.parse_unary()?;
                Ok(apply_unary(val, |x| -x))
            }
            Some(Token::Plus) => {
                self.next();
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<Value> {
        match self.next() {
            Some(Token::Number(n)) => Ok(Value::Scalar(n)),
            Some(Token::BracketTag(tag)) => self.lookup_vector(&tag),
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
                        return Err(anyhow!("Expected ')' after arguments to '{}'", name));
                    }
                    eval_function(&name.to_ascii_lowercase(), args, self.n_rows)
                } else {
                    self.lookup_vector(&name)
                }
            }
            Some(Token::LParen) => {
                let inner = self.parse_expr()?;
                if !matches!(self.next(), Some(Token::RParen)) {
                    return Err(anyhow!("Missing closing ')'"));
                }
                Ok(inner)
            }
            other => Err(anyhow!("Unexpected token {:?} in formula", other)),
        }
    }

    fn lookup_vector(&self, name: &str) -> Result<Value> {
        self.vectors
            .get(name)
            .cloned()
            .map(Value::Vector)
            .ok_or_else(|| anyhow!("Unknown vector '{}'. Use [TagName] to reference a column.", name))
    }
}

fn apply_unary<F: Fn(f64) -> f64>(val: Value, f: F) -> Value {
    match val {
        Value::Scalar(s) => Value::Scalar(f(s)),
        Value::Vector(v) => Value::Vector(v.into_iter().map(f).collect()),
    }
}

fn apply_binary<F: Fn(f64, f64) -> f64>(a: Value, b: Value, n: usize, f: F) -> Value {
    match (a, b) {
        (Value::Scalar(x), Value::Scalar(y)) => Value::Scalar(f(x, y)),
        (Value::Vector(vx), Value::Scalar(y)) => Value::Vector(vx.into_iter().map(|x| f(x, y)).collect()),
        (Value::Scalar(x), Value::Vector(vy)) => Value::Vector(vy.into_iter().map(|y| f(x, y)).collect()),
        (Value::Vector(vx), Value::Vector(vy)) => Value::Vector(
            (0..n)
                .map(|i| f(vx.get(i).copied().unwrap_or(0.0), vy.get(i).copied().unwrap_or(0.0)))
                .collect(),
        ),
    }
}

/// Extensible math & time-series function evaluator.
fn eval_function(name: &str, args: Vec<Value>, n_rows: usize) -> Result<Value> {
    let expect = |k: usize| -> Result<()> {
        if args.len() != k {
            Err(anyhow!("Function '{}()' expects {} argument(s), got {}", name, k, args.len()))
        } else {
            Ok(())
        }
    };

    match name {
        "ln" => {
            expect(1)?;
            Ok(apply_unary(args[0].clone(), |x| x.max(1e-12).ln()))
        }
        "log10" => {
            expect(1)?;
            Ok(apply_unary(args[0].clone(), |x| x.max(1e-12).log10()))
        }
        "exp" => {
            expect(1)?;
            Ok(apply_unary(args[0].clone(), |x| x.clamp(-50.0, 50.0).exp()))
        }
        "abs" => {
            expect(1)?;
            Ok(apply_unary(args[0].clone(), |x| x.abs()))
        }
        "sqrt" => {
            expect(1)?;
            Ok(apply_unary(args[0].clone(), |x| x.max(0.0).sqrt()))
        }
        "min" => {
            expect(2)?;
            Ok(apply_binary(args[0].clone(), args[1].clone(), n_rows, f64::min))
        }
        "max" => {
            expect(2)?;
            Ok(apply_binary(args[0].clone(), args[1].clone(), n_rows, f64::max))
        }
        "clamp" => {
            expect(3)?;
            let v = args[0].clone().into_vec(n_rows);
            let lo = args[1].as_scalar()?;
            let hi = args[2].as_scalar()?;
            let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
            Ok(Value::Vector(v.into_iter().map(|x| x.clamp(lo, hi)).collect()))
        }
        "ema" => {
            expect(2)?;
            let v = args[0].clone().into_vec(n_rows);
            let alpha = args[1].as_scalar()?.clamp(0.001, 1.0);
            let mut out = Vec::with_capacity(v.len());
            let mut y = v.first().copied().unwrap_or(0.0);
            for &x in &v {
                y += alpha * (x - y);
                out.push(y);
            }
            Ok(Value::Vector(out))
        }
        "ma" => {
            expect(2)?;
            let v = args[0].clone().into_vec(n_rows);
            let win = (args[1].as_scalar()?.round() as usize).clamp(1, v.len().max(1));
            let mut out = Vec::with_capacity(v.len());
            let mut sum = 0.0;
            for i in 0..v.len() {
                sum += v[i];
                if i >= win {
                    sum -= v[i - win];
                }
                let denom = (i + 1).min(win) as f64;
                out.push(sum / denom);
            }
            Ok(Value::Vector(out))
        }
        "despike" => {
            expect(2)?;
            let v = args[0].clone().into_vec(n_rows);
            let k_thresh = args[1].as_scalar()?.max(0.5);
            Ok(Value::Vector(despike_median_mad(&v, 7, k_thresh)))
        }
        "delay" => {
            expect(2)?;
            let v = args[0].clone().into_vec(n_rows);
            let steps = (args[1].as_scalar()?.round().max(0.0)) as usize;
            let first = v.first().copied().unwrap_or(0.0);
            let out: Vec<f64> = (0..v.len())
                .map(|i| if i >= steps { v[i - steps] } else { first })
                .collect();
            Ok(Value::Vector(out))
        }
        "lead" => {
            expect(2)?;
            let v = args[0].clone().into_vec(n_rows);
            let steps = (args[1].as_scalar()?.round().max(0.0)) as usize;
            let last = v.last().copied().unwrap_or(0.0);
            let out: Vec<f64> = (0..v.len())
                .map(|i| if i + steps < v.len() { v[i + steps] } else { last })
                .collect();
            Ok(Value::Vector(out))
        }
        "diff" => {
            expect(1)?;
            let v = args[0].clone().into_vec(n_rows);
            let out: Vec<f64> = (0..v.len())
                .map(|i| if i == 0 { 0.0 } else { v[i] - v[i - 1] })
                .collect();
            Ok(Value::Vector(out))
        }
        "norm" => {
            expect(1)?;
            let v = args[0].clone().into_vec(n_rows);
            let stats = compute_stats(&v);
            let denom = if stats.std > 1e-12 { stats.std } else { 1.0 };
            Ok(Value::Vector(v.into_iter().map(|x| (x - stats.mean) / denom).collect()))
        }
        _ => Err(anyhow!("Unknown function '{}()'", name)),
    }
}

/// Rolling median + MAD despiker (replaces outliers > k * 1.4826 * MAD with local median).
fn despike_median_mad(values: &[f64], half_win: usize, k: f64) -> Vec<f64> {
    let n = values.len();
    if n < 3 {
        return values.to_vec();
    }
    let mut out = values.to_vec();
    let mut buf = Vec::with_capacity(2 * half_win + 1);
    let mut dev = Vec::with_capacity(2 * half_win + 1);

    for i in 0..n {
        let lo = i.saturating_sub(half_win);
        let hi = (i + half_win).min(n - 1);
        buf.clear();
        for &v in &values[lo..=hi] {
            if v.is_finite() {
                buf.push(v);
            }
        }
        if buf.is_empty() {
            continue;
        }
        buf.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med = buf[buf.len() / 2];

        dev.clear();
        for &v in &buf {
            dev.push((v - med).abs());
        }
        dev.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mad = dev[dev.len() / 2] * 1.4826;
        if mad > 1e-9 && (values[i] - med).abs() > k * mad {
            out[i] = med;
        }
    }
    out
}

/// Reverse of `substitute_formula_bindings`: converts a stored formula containing `[TagName]`
/// references (e.g. `"[TC_REBOIL_PV] - [TI_TOPTR_PV]"`) back into a clean variable expression
/// (`"a - b"`) plus ordered `(var_name, tag_name)` bindings for the Edit Calculated Vector modal.
pub fn unpack_formula_to_bindings(formula: &str) -> (String, Vec<(String, String)>) {
    let mut out = String::with_capacity(formula.len());
    let mut tag_to_var: HashMap<String, String> = HashMap::new();
    let mut bindings: Vec<(String, String)> = Vec::new();
    let mut next_idx: usize = 0;

    let chars: Vec<char> = formula.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == ']') {
                let tag: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                let var = if let Some(existing) = tag_to_var.get(&tag) {
                    existing.clone()
                } else {
                    let v = if next_idx < 26 {
                        ((b'a' + (next_idx as u8)) as char).to_string()
                    } else {
                        format!("v{}", next_idx - 25)
                    };
                    next_idx += 1;
                    tag_to_var.insert(tag.clone(), v.clone());
                    bindings.push((v.clone(), tag));
                    v
                };
                out.push_str(&var);
                i += rel_end + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    (out, bindings)
}
