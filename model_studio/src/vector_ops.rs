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
    FunctionDoc { signature: "cav(x, n)", description: "Centered moving average over n samples (zero-phase)", template: "cav([Tag], 19)" },
    FunctionDoc { signature: "despike(x, k)", description: "Rolling median despike (threshold k * MAD)", template: "despike([Tag], 3.5)" },
    FunctionDoc { signature: "shift(x, steps)", description: "Time-shift by N samples (+ delay, - lead)", template: "shift([Tag], -36)" },
    FunctionDoc { signature: "delay(x, steps)", description: "Delay (shift right) by N samples", template: "delay([Tag], 2)" },
    FunctionDoc { signature: "lead(x, steps)", description: "Lead (shift left) by N samples", template: "lead([Tag], 2)" },
    FunctionDoc { signature: "diff(x)", description: "First difference x[k] - x[k-1]", template: "diff([Tag])" },
    FunctionDoc { signature: "pwl(x, x0, y0, ...)", description: "Piecewise-linear transform through (xi, yi) pairs", template: "pwl([Tag], 0, 0, 50, 70, 100, 100)" },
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
        "cav" => {
            expect(2)?;
            let v = args[0].clone().into_vec(n_rows);
            let win = (args[1].as_scalar()?.round() as usize).clamp(1, v.len().max(1));
            let left_half = win / 2;
            let right_half = win - 1 - left_half;
            let mut prefix = Vec::with_capacity(v.len() + 1);
            prefix.push(0.0);
            for &x in &v {
                prefix.push(prefix[prefix.len() - 1] + if x.is_finite() { x } else { 0.0 });
            }
            let mut out = Vec::with_capacity(v.len());
            for i in 0..v.len() {
                let lo = i.saturating_sub(left_half);
                let hi = (i + right_half).min(v.len() - 1);
                let count = (hi - lo + 1) as f64;
                out.push((prefix[hi + 1] - prefix[lo]) / count);
            }
            Ok(Value::Vector(out))
        }
        "despike" => {
            expect(2)?;
            let v = args[0].clone().into_vec(n_rows);
            let k_thresh = args[1].as_scalar()?.max(0.5);
            Ok(Value::Vector(despike_median_mad(&v, 7, k_thresh)))
        }
        "shift" => {
            expect(2)?;
            let v = args[0].clone().into_vec(n_rows);
            let signed = args[1].as_scalar()?.round() as isize;
            if v.is_empty() || signed == 0 {
                return Ok(Value::Vector(v));
            }
            let n = v.len();
            let first = v[0];
            let last = v[n - 1];
            let out: Vec<f64> = if signed > 0 {
                let steps = signed as usize;
                (0..n).map(|i| if i >= steps { v[i - steps] } else { first }).collect()
            } else {
                let steps = (-signed) as usize;
                (0..n).map(|i| if i + steps < n { v[i + steps] } else { last }).collect()
            };
            Ok(Value::Vector(out))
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
        "pwl" => {
            if args.len() < 5 || (args.len() - 1) % 2 != 0 {
                return Err(anyhow!(
                    "Function 'pwl()' expects (x, x0, y0, x1, y1, ...) with at least 2 breakpoint pairs"
                ));
            }
            let v = args[0].clone().into_vec(n_rows);
            let mut pts: Vec<(f64, f64)> = Vec::with_capacity((args.len() - 1) / 2);
            for pair in args[1..].chunks_exact(2) {
                pts.push((pair[0].as_scalar()?, pair[1].as_scalar()?));
            }
            pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let eval_pt = |x: f64| -> f64 {
                if !x.is_finite() {
                    return x;
                }
                let m = pts.len();
                let seg = if x <= pts[0].0 {
                    0
                } else if x >= pts[m - 1].0 {
                    m - 2
                } else {
                    pts.windows(2)
                        .position(|w| x >= w[0].0 && x <= w[1].0)
                        .unwrap_or(m - 2)
                };
                let (x0, y0) = pts[seg];
                let (x1, y1) = pts[seg + 1];
                let dx = x1 - x0;
                if dx.abs() < 1e-12 {
                    y0
                } else {
                    y0 + (x - x0) / dx * (y1 - y0)
                }
            };
            Ok(Value::Vector(v.into_iter().map(eval_pt).collect()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cav_shift_pwl_ops() {
        let mut map = HashMap::new();
        map.insert("X".to_string(), vec![0.0, 0.0, 10.0, 10.0, 10.0, 0.0]);
        let cav_res = evaluate_formula("cav([X], 3)", &map, 6).unwrap();
        assert!((cav_res[2] - 20.0 / 3.0).abs() < 1e-9);
        assert!((cav_res[3] - 10.0).abs() < 1e-9);

        let sh_lead = evaluate_formula("shift([X], -2)", &map, 6).unwrap();
        assert_eq!(sh_lead, vec![10.0, 10.0, 10.0, 0.0, 0.0, 0.0]);

        let sh_delay = evaluate_formula("shift([X], 2)", &map, 6).unwrap();
        assert_eq!(sh_delay, vec![0.0, 0.0, 0.0, 0.0, 10.0, 10.0]);

        let pwl_res = evaluate_formula("pwl([X], 0, 0, 5, 10, 10, 15)", &map, 6).unwrap();
        assert!((pwl_res[0] - 0.0).abs() < 1e-9);
        assert!((pwl_res[2] - 15.0).abs() < 1e-9);
    }

    #[test]
    fn test_dc4_amsp_calculated_vectors_and_edits() {
        let path = std::path::Path::new("../resources/dc4.amsp");
        if !path.exists() {
            return;
        }
        let proj = crate::project::StudioProject::load_from_file(path)
            .expect("dc4.amsp should load cleanly");
        let ds = &proj.datasets[0];
        assert_eq!(ds.vectors.len(), 30, "21 raw + 9 calculated vectors");
        assert_eq!(ds.interpolations.len(), 25, "25 AI_DISTC5_PV spike interpolations");
        assert_eq!(ds.slices.len(), 6, "6 vector-scoped bad slices");
        assert_eq!(proj.ctrl().cases.len(), 19, "19 DC4 identification cases");
        assert_eq!(proj.ctrl().master.cvs.len(), 9);
        assert_eq!(proj.ctrl().master.mvs.len(), 4);
        assert_eq!(proj.ctrl().master.dvs.len(), 1);

        // Verify sacred raw_values on AI_DISTC5_PV still hold the original spike (>0.99),
        // while effective values were cleanly interpolated down (~0.635)!
        let c5 = ds.vectors.iter().find(|v| v.name == "AI_DISTC5_PV").unwrap();
        let raw_peak = c5.raw_values[1571..1597].iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let eff_peak = c5.values[1571..1597].iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(raw_peak > 0.98, "raw spike must remain sacred: {}", raw_peak);
        assert!(eff_peak < 0.66, "interpolated peak must be smooth: {}", eff_peak);

        // Verify every calculated vector evaluated to 21,526 finite samples and matches exact reference math
        let get_v = |name: &str| -> &[f64] {
            &ds.vectors.iter().find(|v| v.name == name).unwrap().values
        };
        for cname in [
            "DP_DEBUT_F", "FI_FEED_F", "RVP_SHiFT",
            "AI_DIST_C5_CAV", "AI_DIST_C5_IS", "AI_DIST_C5_IST",
            "AYc5", "PCT_Calc", "LI_Accum_DIFF",
        ] {
            let vals = get_v(cname);
            assert_eq!(vals.len(), 21526, "{} length mismatch", cname);
            assert!(vals.iter().all(|x| x.is_finite()), "{} has non-finite values", cname);
        }
        assert!((get_v("DP_DEBUT_F")[0] - 4.00344).abs() < 1e-4);
        assert!((get_v("RVP_SHiFT")[0] - 10.00707).abs() < 1e-4);
        assert!((get_v("AI_DIST_C5_CAV")[0] - 0.31748).abs() < 1e-4);
        assert!((get_v("AI_DIST_C5_IS")[0] - 0.97511).abs() < 1e-3);
        assert!((get_v("AYc5")[0] - 1.28774).abs() < 1e-4);
        assert!((get_v("PCT_Calc")[0] - 159.92814).abs() < 1e-4);
        assert!((get_v("LI_Accum_DIFF")[500] - (-0.2325)).abs() < 1e-4);

        // Verify AI_DIST_C5_IST differs from AI_DIST_C5_IS via the 10-point PWL transform
        let is_val = get_v("AI_DIST_C5_IS")[0];
        let ist_val = get_v("AI_DIST_C5_IST")[0];
        assert!(ist_val > is_val + 0.15, "PWL transform should lift ~0.975 to ~1.27 (got {} vs {})", ist_val, is_val);

        // Verify PC_TOP_OP saturation slices are strictly vector-scoped (NOT global!)
        let sat = ds.slices.iter().find(|s| s.name == "op saturation").unwrap();
        assert!(!sat.is_global());
        assert!(sat.applies_to_vector("PC_TOP_OP"));
        assert!(sat.applies_to_vector("PC_TOP_SP"));
        assert!(!sat.applies_to_vector("DP_DEBUT_PV"));
    }
}
