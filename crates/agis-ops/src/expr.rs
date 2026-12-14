//! The expression language of `filter`: a small, safe subset of SQL `WHERE`.
//!
//! ```text
//! population > 1000 AND (type = 'shop' OR type IN ('cafe', 'bar'))
//! name LIKE 'Rīga%'   area_m2 / 10000 >= 5   NOT closed   comment IS NULL
//! ```
//!
//! Fields are bare names or "double quoted"; text is 'single quoted' ('' for a quote). Numbers,
//! TRUE, FALSE and NULL; `= != <> < <= > >=`, `+ - * / %`, `AND OR NOT`, `IS [NOT] NULL`,
//! `[NOT] IN (...)`, `[NOT] LIKE` / `ILIKE` with `%` and `_`, `[NOT] BETWEEN a AND b`, and the
//! functions `lower`, `upper`, `length`, `abs`, `round`. Comparisons with NULL are unknown, as in
//! SQL, and `filter` keeps only features where the expression is true. Text that looks like a
//! number compares as a number with numbers. Only true and false are conditions: a number or
//! text where one belongs (`WHERE n`) is unknown, never kept, and `filter` warns about it.

use agis_core::{Error, Result};
use serde_json::{Map, Value};

/// Longest expression accepted, in bytes.
pub const MAX_LEN: usize = 10_000;
/// Deepest nesting of parentheses and operators.
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
}

fn err(msg: impl std::fmt::Display) -> Error {
    Error::Invalid(format!("`where`: {msg}"))
}

const KEYWORDS: &[&str] = &[
    "AND", "OR", "NOT", "IS", "NULL", "IN", "LIKE", "ILIKE", "BETWEEN", "TRUE", "FALSE",
];

fn lex(src: &str) -> Result<Vec<Tok>> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || chars[i] == '.'
                    || chars[i] == 'e'
                    || chars[i] == 'E'
                    || ((chars[i] == '-' || chars[i] == '+') && matches!(chars[i - 1], 'e' | 'E')))
            {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            let n: f64 = s
                .parse()
                .map_err(|_| err(format!("`{s}` is not a number")))?;
            out.push(Tok::Num(n));
            continue;
        }
        if c == '\'' || c == '"' {
            let quote = c;
            let mut s = String::new();
            i += 1;
            loop {
                match chars.get(i) {
                    None => {
                        return Err(err(format!(
                            "unclosed {quote}: text is 'single quoted', field names \"double \
                             quoted\""
                        )));
                    }
                    Some(&ch) if ch == quote => {
                        if chars.get(i + 1) == Some(&quote) {
                            s.push(quote);
                            i += 2;
                        } else {
                            i += 1;
                            break;
                        }
                    }
                    Some(&ch) => {
                        s.push(ch);
                        i += 1;
                    }
                }
            }
            out.push(if quote == '\'' {
                Tok::Str(s)
            } else {
                Tok::Ident(s)
            });
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let s: String = chars[start..i].iter().collect();
            let upper = s.to_ascii_uppercase();
            match KEYWORDS.iter().find(|k| **k == upper) {
                Some(k) => out.push(Tok::Op(k)),
                None => out.push(Tok::Ident(s)),
            }
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let op = match two.as_str() {
            "<=" => Some("<="),
            ">=" => Some(">="),
            "!=" | "<>" => Some("!="),
            "==" => Some("="),
            _ => None,
        };
        if let Some(op) = op {
            out.push(Tok::Op(op));
            i += 2;
            continue;
        }
        let tok = match c {
            '(' => Tok::LParen,
            ')' => Tok::RParen,
            ',' => Tok::Comma,
            '=' => Tok::Op("="),
            '<' => Tok::Op("<"),
            '>' => Tok::Op(">"),
            '+' => Tok::Op("+"),
            '-' => Tok::Op("-"),
            '*' => Tok::Op("*"),
            '/' => Tok::Op("/"),
            '%' => Tok::Op("%"),
            other => return Err(err(format!("unexpected character `{other}`"))),
        };
        out.push(tok);
        i += 1;
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Lit(Val),
    Field(String),
    Unary(&'static str, Box<Node>),
    Binary(&'static str, Box<Node>, Box<Node>),
    IsNull(Box<Node>, bool),
    In(Box<Node>, Vec<Node>, bool),
    Like(Box<Node>, Box<Node>, bool, bool),
    Between(Box<Node>, Box<Node>, Box<Node>, bool),
    Call(String, Vec<Node>),
}

/// A value during evaluation.
#[derive(Debug, Clone, PartialEq)]
enum Val {
    Null,
    Num(f64),
    Str(String),
    Bool(bool),
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn is_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if *o == op)
    }
    fn eat_op(&mut self, op: &str) -> bool {
        let yes = self.is_op(op);
        if yes {
            self.pos += 1;
        }
        yes
    }
    fn expect(&mut self, t: Tok, what: &str) -> Result<()> {
        if self.peek() == Some(&t) {
            self.pos += 1;
            Ok(())
        } else {
            Err(err(format!("expected {what}{}", self.near())))
        }
    }
    fn near(&self) -> String {
        match self.peek() {
            None => " at the end".into(),
            Some(t) => format!(" near {}", describe(t)),
        }
    }
    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(err(format!("nested more than {MAX_DEPTH} levels deep")));
        }
        Ok(())
    }

    fn or(&mut self) -> Result<Node> {
        self.enter()?;
        let mut l = self.and()?;
        while self.eat_op("OR") {
            l = Node::Binary("OR", Box::new(l), Box::new(self.and()?));
        }
        self.depth -= 1;
        Ok(l)
    }
    fn and(&mut self) -> Result<Node> {
        let mut l = self.not()?;
        while self.eat_op("AND") {
            l = Node::Binary("AND", Box::new(l), Box::new(self.not()?));
        }
        Ok(l)
    }
    fn not(&mut self) -> Result<Node> {
        if self.eat_op("NOT") {
            self.enter()?;
            let n = Node::Unary("NOT", Box::new(self.not()?));
            self.depth -= 1;
            return Ok(n);
        }
        self.cmp()
    }
    fn cmp(&mut self) -> Result<Node> {
        let l = self.add()?;
        for op in ["=", "!=", "<", "<=", ">", ">="] {
            if self.eat_op(op) {
                return Ok(Node::Binary(op, Box::new(l), Box::new(self.add()?)));
            }
        }
        if self.eat_op("IS") {
            let negated = self.eat_op("NOT");
            if !self.eat_op("NULL") {
                return Err(err(format!("expected NULL after IS{}", self.near())));
            }
            return Ok(Node::IsNull(Box::new(l), negated));
        }
        let negated = self.is_op("NOT")
            && matches!(
                self.toks.get(self.pos + 1),
                Some(Tok::Op("IN" | "LIKE" | "ILIKE" | "BETWEEN"))
            );
        if negated {
            self.pos += 1;
        }
        if self.eat_op("IN") {
            self.expect(Tok::LParen, "( after IN")?;
            let mut items = vec![self.add()?];
            while self.peek() == Some(&Tok::Comma) {
                self.pos += 1;
                items.push(self.add()?);
            }
            self.expect(Tok::RParen, ") to close the IN list")?;
            return Ok(Node::In(Box::new(l), items, negated));
        }
        for (op, ci) in [("LIKE", false), ("ILIKE", true)] {
            if self.eat_op(op) {
                return Ok(Node::Like(Box::new(l), Box::new(self.add()?), ci, negated));
            }
        }
        if self.eat_op("BETWEEN") {
            let lo = self.add()?;
            if !self.eat_op("AND") {
                return Err(err(format!("expected AND in BETWEEN{}", self.near())));
            }
            let hi = self.add()?;
            return Ok(Node::Between(
                Box::new(l),
                Box::new(lo),
                Box::new(hi),
                negated,
            ));
        }
        if negated {
            return Err(err("expected IN, LIKE or BETWEEN after NOT"));
        }
        Ok(l)
    }
    fn add(&mut self) -> Result<Node> {
        let mut l = self.mul()?;
        loop {
            let op = if self.eat_op("+") {
                "+"
            } else if self.eat_op("-") {
                "-"
            } else {
                return Ok(l);
            };
            l = Node::Binary(op, Box::new(l), Box::new(self.mul()?));
        }
    }
    fn mul(&mut self) -> Result<Node> {
        let mut l = self.unary()?;
        loop {
            let op = if self.eat_op("*") {
                "*"
            } else if self.eat_op("/") {
                "/"
            } else if self.eat_op("%") {
                "%"
            } else {
                return Ok(l);
            };
            l = Node::Binary(op, Box::new(l), Box::new(self.unary()?));
        }
    }
    fn unary(&mut self) -> Result<Node> {
        if self.eat_op("-") {
            self.enter()?;
            let n = Node::Unary("-", Box::new(self.unary()?));
            self.depth -= 1;
            return Ok(n);
        }
        self.primary()
    }
    fn primary(&mut self) -> Result<Node> {
        let t = self
            .peek()
            .cloned()
            .ok_or_else(|| err("the expression ends too early"))?;
        self.pos += 1;
        match t {
            Tok::Num(n) => Ok(Node::Lit(Val::Num(n))),
            Tok::Str(s) => Ok(Node::Lit(Val::Str(s))),
            Tok::Op("TRUE") => Ok(Node::Lit(Val::Bool(true))),
            Tok::Op("FALSE") => Ok(Node::Lit(Val::Bool(false))),
            Tok::Op("NULL") => Ok(Node::Lit(Val::Null)),
            Tok::LParen => {
                let e = self.or()?;
                self.expect(Tok::RParen, ")")?;
                Ok(e)
            }
            Tok::Ident(name) if self.peek() == Some(&Tok::LParen) => {
                self.pos += 1;
                let mut args = vec![];
                if self.peek() != Some(&Tok::RParen) {
                    args.push(self.or()?);
                    while self.peek() == Some(&Tok::Comma) {
                        self.pos += 1;
                        args.push(self.or()?);
                    }
                }
                self.expect(Tok::RParen, ") to close the function call")?;
                let f = name.to_ascii_lowercase();
                let arity = match f.as_str() {
                    "lower" | "upper" | "length" | "abs" => 1..=1,
                    "round" => 1..=2,
                    _ => {
                        return Err(err(format!(
                            "unknown function `{name}`; available: lower, upper, length, abs, \
                             round"
                        )));
                    }
                };
                if !arity.contains(&args.len()) {
                    return Err(err(format!("`{f}` takes {arity:?} argument(s)")));
                }
                Ok(Node::Call(f, args))
            }
            Tok::Ident(name) => Ok(Node::Field(name)),
            other => Err(err(format!("unexpected {}", describe(&other)))),
        }
    }
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Num(n) => format!("number {n}"),
        Tok::Str(s) => format!("'{s}'"),
        Tok::Ident(s) => format!("`{s}`"),
        Tok::Op(o) => format!("`{o}`"),
        Tok::LParen => "`(`".into(),
        Tok::RParen => "`)`".into(),
        Tok::Comma => "`,`".into(),
    }
}

/// A parsed expression, checked against the fields of a layer.
#[derive(Debug, Clone)]
pub struct Expr {
    root: Node,
    /// Fields used directly as conditions (`NOT closed`): they must hold true or false.
    flags: Vec<String>,
}

impl Expr {
    /// Parses `src`; every field it names must be in `fields`.
    pub fn parse(src: &str, fields: &[String]) -> Result<Expr> {
        Self::parse_checked(src, Some(fields))
    }

    /// Parses `src`, checking field names only when `fields` is given (an empty layer has no
    /// fields to check against).
    pub fn parse_checked(src: &str, fields: Option<&[String]>) -> Result<Expr> {
        if src.len() > MAX_LEN {
            return Err(err(format!("longer than {MAX_LEN} bytes")));
        }
        if src.trim().is_empty() {
            return Err(err("empty; write a condition such as `population > 1000`"));
        }
        let mut p = Parser {
            toks: lex(src)?,
            pos: 0,
            depth: 0,
        };
        let root = p.or()?;
        if p.pos != p.toks.len() {
            return Err(err(format!(
                "unexpected {} after a complete condition; join conditions with AND or OR",
                describe(&p.toks[p.pos])
            )));
        }
        let mut names = vec![];
        collect_fields(&root, &mut names);
        for n in names {
            let Some(fields) = fields else { break };
            if !fields.iter().any(|f| f == n) {
                let hint = match fields.iter().find(|f| f.eq_ignore_ascii_case(n)) {
                    Some(f) => format!("did you mean `{f}`? Names are case-sensitive"),
                    None if fields.is_empty() => "the layer has no fields".into(),
                    None => format!("fields: {}", fields.join(", ")),
                };
                return Err(err(format!(
                    "no field `{n}` ({hint}); text values go in 'single quotes'"
                )));
            }
        }
        let mut flags = vec![];
        check_condition(&root, &mut flags)?;
        flags.sort();
        flags.dedup();
        Ok(Expr { root, flags })
    }

    /// True when the expression is true for these attributes (unknown counts as false).
    pub fn matches(&self, props: &Map<String, Value>) -> bool {
        matches!(eval(&self.root, props), Val::Bool(true))
    }

    /// The fields used directly as conditions that hold something other than true, false or
    /// NULL here. Such a value is unknown, like NULL, so the feature is not kept by `x` nor by
    /// `NOT x`; `filter` reports it.
    pub fn non_boolean_flags<'a>(&'a self, props: &Map<String, Value>) -> Vec<&'a str> {
        self.flags
            .iter()
            .filter(|f| !matches!(props.get(*f), None | Some(Value::Null | Value::Bool(_))))
            .map(String::as_str)
            .collect()
    }
}

fn collect_fields<'a>(n: &'a Node, out: &mut Vec<&'a str>) {
    match n {
        Node::Lit(_) => {}
        Node::Field(f) => out.push(f),
        Node::Unary(_, a) | Node::IsNull(a, _) => collect_fields(a, out),
        Node::Binary(_, a, b) | Node::Like(a, b, _, _) => {
            collect_fields(a, out);
            collect_fields(b, out);
        }
        Node::Between(a, b, c, _) => {
            collect_fields(a, out);
            collect_fields(b, out);
            collect_fields(c, out);
        }
        Node::In(a, items, _) => {
            collect_fields(a, out);
            items.iter().for_each(|i| collect_fields(i, out));
        }
        Node::Call(_, args) => args.iter().for_each(|i| collect_fields(i, out)),
    }
}

fn from_json(v: Option<&Value>) -> Val {
    match v {
        None | Some(Value::Null) => Val::Null,
        Some(Value::Bool(b)) => Val::Bool(*b),
        Some(Value::Number(n)) => n.as_f64().map_or(Val::Null, Val::Num),
        Some(Value::String(s)) => Val::Str(s.clone()),
        Some(other) => Val::Str(other.to_string()),
    }
}

fn num(v: &Val) -> Option<f64> {
    match v {
        Val::Num(n) => Some(*n),
        Val::Str(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

fn text(v: &Val) -> Option<String> {
    match v {
        Val::Null => None,
        Val::Num(n) => Some(format_num(*n)),
        Val::Str(s) => Some(s.clone()),
        Val::Bool(b) => Some(b.to_string()),
    }
}

fn format_num(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        n.to_string()
    }
}

/// Orders two values: numbers numerically (text that parses as a number counts), text by
/// code point, booleans false < true. `None` when either is NULL or they cannot be compared.
fn compare(a: &Val, b: &Val) -> Option<std::cmp::Ordering> {
    match (a, b) {
        (Val::Null, _) | (_, Val::Null) => None,
        (Val::Bool(x), Val::Bool(y)) => Some(x.cmp(y)),
        (Val::Str(x), Val::Str(y)) => Some(x.cmp(y)),
        _ => match (num(a), num(b)) {
            (Some(x), Some(y)) => x.partial_cmp(&y),
            _ => Some(text(a)?.cmp(&text(b)?)),
        },
    }
}

/// Only true and false are truth values. Anything else used as a condition is unknown, so
/// `x` and `NOT x` agree that the feature is not kept.
fn truth(v: &Val) -> Option<bool> {
    match v {
        Val::Bool(b) => Some(*b),
        _ => None,
    }
}

/// Refuses a number or text where a condition belongs (`WHERE n`, `a AND 'x'`), and collects
/// the fields used directly as conditions, whose values are checked while filtering.
fn check_condition(n: &Node, flags: &mut Vec<String>) -> Result<()> {
    match n {
        Node::Lit(Val::Bool(_) | Val::Null) => Ok(()),
        Node::Field(f) => {
            flags.push(f.clone());
            Ok(())
        }
        Node::Unary("NOT", a) => check_condition(a, flags),
        Node::Binary("AND" | "OR", a, b) => {
            check_condition(a, flags)?;
            check_condition(b, flags)
        }
        Node::Binary("+" | "-" | "*" | "/" | "%", ..) | Node::Unary(..) => Err(err(
            "a calculation is used as a condition; compare it, e.g. `area_m2 / 10000 > 5`",
        )),
        Node::Binary(..) | Node::IsNull(..) | Node::In(..) | Node::Like(..) | Node::Between(..) => {
            Ok(())
        }
        Node::Lit(_) => Err(err(
            "a number or text is used as a condition; compare a field with it, e.g. `n != 0` \
             or `kind = 'shop'`",
        )),
        Node::Call(name, _) => Err(err(format!(
            "`{name}(...)` gives a value, not a condition; compare it, e.g. `{name}(x) > 0`"
        ))),
    }
}

fn from_truth(b: Option<bool>) -> Val {
    b.map_or(Val::Null, Val::Bool)
}

fn eval(n: &Node, p: &Map<String, Value>) -> Val {
    match n {
        Node::Lit(v) => v.clone(),
        Node::Field(f) => from_json(p.get(f)),
        Node::Unary("NOT", a) => from_truth(truth(&eval(a, p)).map(|b| !b)),
        Node::Unary(_, a) => num(&eval(a, p)).map_or(Val::Null, |x| Val::Num(-x)),
        Node::Binary("AND", a, b) => {
            let (x, y) = (truth(&eval(a, p)), truth(&eval(b, p)));
            from_truth(match (x, y) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            })
        }
        Node::Binary("OR", a, b) => {
            let (x, y) = (truth(&eval(a, p)), truth(&eval(b, p)));
            from_truth(match (x, y) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            })
        }
        Node::Binary(op @ ("+" | "-" | "*" | "/" | "%"), a, b) => {
            let (x, y) = (eval(a, p), eval(b, p));
            match (num(&x), num(&y)) {
                (Some(x), Some(y)) => {
                    let r = match *op {
                        "+" => x + y,
                        "-" => x - y,
                        "*" => x * y,
                        "/" => x / y,
                        _ => x % y,
                    };
                    if r.is_finite() {
                        Val::Num(r)
                    } else {
                        Val::Null
                    }
                }
                // `+` joins text when either side is not a number.
                _ if *op == "+" => match (text(&x), text(&y)) {
                    (Some(x), Some(y)) => Val::Str(x + &y),
                    _ => Val::Null,
                },
                _ => Val::Null,
            }
        }
        Node::Binary(op, a, b) => {
            let ord = compare(&eval(a, p), &eval(b, p));
            from_truth(ord.map(|o| match *op {
                "=" => o.is_eq(),
                "!=" => o.is_ne(),
                "<" => o.is_lt(),
                "<=" => o.is_le(),
                ">" => o.is_gt(),
                _ => o.is_ge(),
            }))
        }
        Node::IsNull(a, negated) => Val::Bool((eval(a, p) == Val::Null) != *negated),
        Node::In(a, items, negated) => {
            let x = eval(a, p);
            if x == Val::Null {
                return Val::Null;
            }
            let mut unknown = false;
            for i in items {
                match compare(&x, &eval(i, p)) {
                    Some(o) if o.is_eq() => return Val::Bool(!negated),
                    None => unknown = true,
                    _ => {}
                }
            }
            if unknown {
                Val::Null
            } else {
                Val::Bool(*negated)
            }
        }
        Node::Like(a, pat, ci, negated) => match (text(&eval(a, p)), text(&eval(pat, p))) {
            (Some(s), Some(pat)) => {
                let (s, pat) = if *ci {
                    (s.to_lowercase(), pat.to_lowercase())
                } else {
                    (s, pat)
                };
                Val::Bool(like(&s, &pat) != *negated)
            }
            _ => Val::Null,
        },
        Node::Between(a, lo, hi, negated) => {
            let x = eval(a, p);
            match (compare(&x, &eval(lo, p)), compare(&x, &eval(hi, p))) {
                (Some(l), Some(h)) => Val::Bool((l.is_ge() && h.is_le()) != *negated),
                _ => Val::Null,
            }
        }
        Node::Call(f, args) => {
            let x = eval(&args[0], p);
            match f.as_str() {
                "lower" => text(&x).map_or(Val::Null, |s| Val::Str(s.to_lowercase())),
                "upper" => text(&x).map_or(Val::Null, |s| Val::Str(s.to_uppercase())),
                "length" => text(&x).map_or(Val::Null, |s| Val::Num(s.chars().count() as f64)),
                "abs" => num(&x).map_or(Val::Null, |n| Val::Num(n.abs())),
                _ => {
                    let digits = args.get(1).map(|d| num(&eval(d, p)));
                    match (num(&x), digits) {
                        (Some(n), None) => Val::Num(n.round()),
                        (Some(n), Some(Some(d))) => {
                            let m = 10f64.powi(d.clamp(-15.0, 15.0) as i32);
                            Val::Num((n * m).round() / m)
                        }
                        _ => Val::Null,
                    }
                }
            }
        }
    }
}

/// SQL LIKE: `%` any run of characters, `_` one character. Linear-time greedy matching with
/// one backtrack point, so hostile patterns cannot blow up.
fn like(s: &str, pat: &str) -> bool {
    let s: Vec<char> = s.chars().collect();
    let p: Vec<char> = pat.chars().collect();
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while i < s.len() {
        if j < p.len() && (p[j] == '_' || p[j] == s[i]) && p[j] != '%' {
            i += 1;
            j += 1;
        } else if j < p.len() && p[j] == '%' {
            star = Some((j, i));
            j += 1;
        } else if let Some((sj, si)) = star {
            j = sj + 1;
            i = si + 1;
            star = Some((sj, si + 1));
        } else {
            return false;
        }
    }
    p[j..].iter().all(|c| *c == '%')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn props(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn check(src: &str, p: &Value) -> bool {
        let fields: Vec<String> = p.as_object().unwrap().keys().cloned().collect();
        Expr::parse(src, &fields)
            .unwrap()
            .matches(&props(p.clone()))
    }

    #[test]
    fn evaluates() {
        let p = json!({"pop": 1500, "name": "Rīga", "kind": "city", "code": "007", "x": null, "ok": true});
        assert!(check("pop > 1000", &p));
        assert!(check("pop > 1000 AND (kind = 'city' OR kind = 'town')", &p));
        assert!(check("kind IN ('town', 'city')", &p));
        assert!(check("kind NOT IN ('town')", &p));
        assert!(check("name LIKE 'R_ga'", &p));
        assert!(check("name ILIKE 'rī%'", &p));
        assert!(check("x IS NULL AND pop IS NOT NULL", &p));
        assert!(!check("x = 1", &p));
        assert!(!check("NOT x = 1", &p), "unknown stays unknown");
        assert!(check("pop / 100 BETWEEN 10 AND 20", &p));
        assert!(
            check("code = 7", &p),
            "text that is a number compares as a number"
        );
        assert!(check("code = '007'", &p));
        assert!(check("ok", &p));
        assert!(check("\"pop\" >= 1500 and lower(name) = 'rīga'", &p));
        assert!(check("round(pop / 7, 1) = 214.3", &p));
        assert!(check("-pop < 0 AND length(name) = 4", &p));
    }

    #[test]
    fn errors_explain() {
        let fields = vec!["Pop".to_string(), "name".to_string()];
        let e = |s: &str| Expr::parse(s, &fields).unwrap_err().to_string();
        assert!(
            e("pop > 1").contains("did you mean `Pop`"),
            "{}",
            e("pop > 1")
        );
        assert!(e("name = Riga").contains("single quotes"));
        assert!(e("Pop > ").contains("ends too early"));
        assert!(e("Pop > 1 2").contains("AND or OR"));
        assert!(e("name = 'x").contains("unclosed"));
        assert!(e("foo(1)").contains("unknown function"));
        assert!(e(&"(".repeat(200)).contains("nested"));
        assert!(e(&"a".repeat(MAX_LEN + 1)).contains("longer"));
        assert!(e("1").contains("compare a field"));
        assert!(e("Pop AND 'x'").contains("compare a field"));
        assert!(e("Pop + 1").contains("calculation"));
        assert!(e("lower(name)").contains("not a condition"));
    }

    #[test]
    fn only_true_and_false_are_conditions() {
        let fields = vec!["n".to_string(), "t".to_string(), "b".to_string()];
        let x = |s: &str| Expr::parse(s, &fields).unwrap();
        for (n, t) in [(json!(1), json!("true")), (json!(0), json!("false"))] {
            let p = props(json!({"n": n, "t": t, "b": true}));
            // A number or text where a condition belongs is unknown both ways, and reported.
            for src in ["n", "NOT n", "t", "NOT t"] {
                assert!(!x(src).matches(&p), "{src} on {p:?}");
                assert_eq!(x(src).non_boolean_flags(&p).len(), 1, "{src}");
            }
            assert!(x("b").matches(&p) && !x("NOT b").matches(&p));
            assert!(x("b").non_boolean_flags(&p).is_empty());
        }
        // An empty layer has no fields to check against.
        assert!(Expr::parse_checked("anything > 1", None).is_ok());
    }

    #[test]
    fn like_is_linear() {
        assert!(like("abcabc", "%b%c"));
        assert!(!like("abc", "a_"));
        assert!(like("", "%"));
        let long = "a".repeat(20_000);
        assert!(like(&long, &"%a".repeat(50)));
        assert!(!like(&long, &("%a".repeat(50) + "b")));
        assert!(!like(&long, "%b%"));
    }
}
