//! Fallback pass that spells out HLSL implicit conversions in generated GLSL 450.
//!
//! Workshop effects are authored against Wallpaper Engine's HLSL compiler, which silently
//! truncates vectors (`vec2 = vec4`), splats scalars (`vec3 v = 0`), promotes `int` to `float`
//! and accepts vector/bool mixes. `naga`'s GLSL frontend rejects all of those. [`legalize`]
//! expands macros, infers the type of every expression and inserts the explicit constructor or
//! swizzle HLSL would have applied. It only runs on shaders that already failed to translate,
//! so shaders that work today keep their exact output.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

type Res<T> = Result<T, String>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    Bool,
    Int,
    Uint,
    Float,
}

#[derive(Clone, PartialEq, Debug)]
enum Ty {
    Void,
    /// Scalar (`n == 1`) or vector.
    Num(Kind, u8),
    /// `matCxR`: columns, rows.
    Mat(u8, u8),
    Array(Box<Ty>, Option<String>),
    Named(String),
    Unknown,
}

const FLOAT: Ty = Ty::Num(Kind::Float, 1);
const INT: Ty = Ty::Num(Kind::Int, 1);
const BOOL: Ty = Ty::Num(Kind::Bool, 1);

impl Ty {
    fn parse(name: &str) -> Option<Self> {
        let vec = |k: Kind, n: &str| match n {
            "2" => Some(Self::Num(k, 2)),
            "3" => Some(Self::Num(k, 3)),
            "4" => Some(Self::Num(k, 4)),
            _ => None,
        };
        match name {
            "void" => return Some(Self::Void),
            "bool" => return Some(BOOL),
            "int" => return Some(INT),
            "uint" => return Some(Self::Num(Kind::Uint, 1)),
            "float" | "double" | "half" => return Some(FLOAT),
            _ => {}
        }
        if let Some(n) = name.strip_prefix("vec") {
            return vec(Kind::Float, n);
        }
        if let Some(n) = name.strip_prefix("ivec") {
            return vec(Kind::Int, n);
        }
        if let Some(n) = name.strip_prefix("uvec") {
            return vec(Kind::Uint, n);
        }
        if let Some(n) = name.strip_prefix("bvec") {
            return vec(Kind::Bool, n);
        }
        if let Some(dims) = name.strip_prefix("mat") {
            let d = |c: u8| (b'2'..=b'4').contains(&c).then(|| c - b'0');
            return match *dims.as_bytes() {
                [n] => d(n).map(|n| Self::Mat(n, n)),
                [c, b'x', r] => Some(Self::Mat(d(c)?, d(r)?)),
                _ => None,
            };
        }
        (name.starts_with("sampler") || name.starts_with("texture2D") || name == "textureCube")
            .then(|| Self::Named(name.to_string()))
    }

    fn glsl(&self) -> String {
        match self {
            Self::Void => "void".into(),
            Self::Num(Kind::Bool, 1) => "bool".into(),
            Self::Num(Kind::Int, 1) => "int".into(),
            Self::Num(Kind::Uint, 1) => "uint".into(),
            Self::Num(Kind::Float, 1) => "float".into(),
            Self::Num(Kind::Bool, n) => format!("bvec{n}"),
            Self::Num(Kind::Int, n) => format!("ivec{n}"),
            Self::Num(Kind::Uint, n) => format!("uvec{n}"),
            Self::Num(Kind::Float, n) => format!("vec{n}"),
            Self::Mat(c, r) if c == r => format!("mat{c}"),
            Self::Mat(c, r) => format!("mat{c}x{r}"),
            Self::Array(t, n) => format!("{}[{}]", t.glsl(), n.as_deref().unwrap_or("")),
            Self::Named(s) => s.clone(),
            Self::Unknown => "?".into(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Lexer and macro expansion
// ---------------------------------------------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
enum Tok {
    Id(String),
    Num(String),
    P(&'static str),
    Dir(String),
}

const PUNCT: [&str; 46] = [
    "<<=", ">>=", "++", "--", "<=", ">=", "==", "!=", "&&", "||", "^^", "+=", "-=", "*=", "/=",
    "%=", "&=", "|=", "^=", "<<", ">>", "+", "-", "*", "/", "%", "<", ">", "=", "!", "~", "&", "|",
    "^", "?", ":", ";", ",", ".", "(", ")", "{", "}", "[", "]", "\\",
];

fn lex(src: &str) -> Res<Vec<Tok>> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if src[i..].starts_with("//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if src[i..].starts_with("/*") {
            i = src[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
        } else if c == b'#' {
            let mut text = String::new();
            for line in src[i..].split('\n') {
                i += line.len() + 1;
                let line = line.split("//").next().unwrap_or("").trim_end();
                if let Some(head) = line.strip_suffix('\\') {
                    text.push_str(head);
                    text.push(' ');
                } else {
                    text.push_str(line);
                    break;
                }
            }
            out.push(Tok::Dir(text));
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Id(src[s..i].to_string()));
        } else if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            let s = i;
            let hex = src[i..].starts_with("0x") || src[i..].starts_with("0X");
            if hex {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
            } else {
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                if i < b.len() && b[i] == b'.' {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                if i < b.len() && matches!(b[i], b'e' | b'E') {
                    let sign = usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
                    if b.get(i + 1 + sign).is_some_and(u8::is_ascii_digit) {
                        i += 1 + sign;
                        while i < b.len() && b[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                }
            }
            let mut n = src[s..i].to_string();
            if i < b.len() && matches!(b[i], b'f' | b'F' | b'h' | b'H') {
                i += 1;
                if !n.contains(['.', 'e', 'E']) {
                    n.push_str(".0");
                }
            } else if i < b.len() && matches!(b[i], b'u' | b'U') {
                i += 1;
                n.push('u');
            }
            out.push(Tok::Num(n));
        } else if let Some(p) = PUNCT.iter().find(|p| src[i..].starts_with(**p)) {
            i += p.len();
            if *p != "\\" {
                out.push(Tok::P(p));
            }
        } else {
            return Err(format!("unexpected byte {c:#x}"));
        }
    }
    Ok(out)
}

struct Macro {
    params: Option<Vec<String>>,
    body: Vec<Tok>,
}

fn parse_define(rest: &str) -> Res<(String, Macro)> {
    let rest = rest.trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    let (name, tail) = rest.split_at(end);
    let (params, body) = match tail.strip_prefix('(').and_then(|t| t.split_once(')')) {
        Some((params, body)) => {
            let names = params.split(',').map(|p| p.trim().to_string());
            (Some(names.filter(|p| !p.is_empty()).collect()), body)
        }
        None => (None, tail),
    };
    Ok((
        name.to_string(),
        Macro {
            params,
            body: lex(body)?,
        },
    ))
}

enum Item {
    Tok(Tok),
    Unhide(String),
}

fn expand(segment: Vec<Tok>, macros: &HashMap<String, Macro>, out: &mut Vec<Tok>) -> Res<()> {
    let mut hidden: Vec<String> = Vec::new();
    let mut stack: Vec<Item> = segment.into_iter().rev().map(Item::Tok).collect();
    let mut budget = 2_000_000usize;
    while let Some(item) = stack.pop() {
        budget = budget.checked_sub(1).ok_or("macro expansion too large")?;
        let tok = match item {
            Item::Unhide(name) => {
                if let Some(pos) = hidden.iter().rposition(|h| *h == name) {
                    hidden.remove(pos);
                }
                continue;
            }
            Item::Tok(tok) => tok,
        };
        let Tok::Id(name) = &tok else {
            out.push(tok);
            continue;
        };
        let Some(mac) = macros.get(name).filter(|_| !hidden.contains(name)) else {
            out.push(tok);
            continue;
        };
        let mut body = mac.body.clone();
        if let Some(params) = &mac.params {
            while let Some(Item::Unhide(h)) = stack.last() {
                let h = h.clone();
                hidden.retain(|x| *x != h);
                stack.pop();
            }
            if !matches!(stack.last(), Some(Item::Tok(Tok::P("(")))) {
                out.push(tok);
                continue;
            }
            stack.pop();
            let mut args: Vec<Vec<Tok>> = vec![Vec::new()];
            let mut depth = 0;
            loop {
                match stack.pop().ok_or("unterminated macro call")? {
                    Item::Unhide(h) => hidden.retain(|x| *x != h),
                    Item::Tok(Tok::P(")")) if depth == 0 => break,
                    Item::Tok(Tok::P(",")) if depth == 0 => args.push(Vec::new()),
                    Item::Tok(t) => {
                        match t {
                            Tok::P("(" | "[" | "{") => depth += 1,
                            Tok::P(")" | "]" | "}") => depth -= 1,
                            _ => {}
                        }
                        if let Some(a) = args.last_mut() {
                            a.push(t);
                        }
                    }
                }
            }
            let mut expanded_args = Vec::with_capacity(args.len());
            for a in args {
                let mut e = Vec::new();
                expand(a, macros, &mut e)?;
                expanded_args.push(e);
            }
            body = body
                .into_iter()
                .flat_map(|t| match &t {
                    Tok::Id(p) => match params.iter().position(|x| x == p) {
                        Some(i) => expanded_args.get(i).cloned().unwrap_or_default(),
                        None => vec![t],
                    },
                    _ => vec![t],
                })
                .collect();
        }
        hidden.push(name.clone());
        stack.push(Item::Unhide(name.clone()));
        stack.extend(body.into_iter().rev().map(Item::Tok));
    }
    Ok(())
}

fn preprocess(src: &str) -> Res<(String, Vec<Tok>)> {
    let mut header = String::new();
    let mut macros: HashMap<String, Macro> = HashMap::new();
    let mut out = Vec::new();
    let mut segment = Vec::new();
    for tok in lex(src)? {
        let Tok::Dir(text) = tok else {
            segment.push(tok);
            continue;
        };
        expand(std::mem::take(&mut segment), &macros, &mut out)?;
        let body = text[1..].trim_start();
        if let Some(rest) = body.strip_prefix("define") {
            let (name, mac) = parse_define(rest)?;
            macros.insert(name, mac);
        } else if let Some(rest) = body.strip_prefix("undef") {
            macros.remove(rest.trim());
        } else if body.starts_with("version") || body.starts_with("extension") {
            header.push_str(&text);
            header.push('\n');
        } else if body.starts_with("if") || body.starts_with("el") {
            return Err(format!("unresolved directive `{text}`"));
        }
    }
    expand(segment, &macros, &mut out)?;
    Ok((header, out))
}

// ---------------------------------------------------------------------------------------------
// Typed syntax-directed rewriter
// ---------------------------------------------------------------------------------------------

/// Rewritten expression. `s` is always safe to use as a postfix operand.
#[derive(Clone)]
struct Expr {
    s: String,
    ty: Ty,
    /// Compile-time constant expression.
    cst: bool,
    /// `(array, index)` when this is one scalar element of an array.
    elem: Option<(String, String)>,
}

impl Expr {
    fn new(s: impl Into<String>, ty: Ty, cst: bool) -> Self {
        Self {
            s: s.into(),
            ty,
            cst,
            elem: None,
        }
    }
}

struct Param {
    ty: Ty,
    out: bool,
}

struct Sig {
    ret: Ty,
    params: Vec<Param>,
}

struct Rewriter {
    t: Vec<Tok>,
    i: usize,
    scopes: Vec<HashMap<String, (Ty, bool)>>,
    funcs: HashMap<String, Vec<Sig>>,
    structs: HashMap<String, Vec<(String, Ty)>>,
    ret: Ty,
    out: String,
    /// Stage inputs, and those the shader assigns to (legal in HLSL, read-only in GLSL).
    inputs: HashSet<String>,
    mutated: HashSet<String>,
    /// Copies from the real stage inputs, emitted at the top of `main`.
    input_copies: String,
}

/// Rewrites `glsl` so every HLSL-style implicit conversion becomes explicit.
pub(crate) fn legalize(glsl: &str) -> Result<String, String> {
    let (header, toks) = preprocess(glsl)?;
    let (text, mutated) = rewrite(header.clone(), toks.clone(), HashSet::new())?;
    if mutated.is_empty() {
        return Ok(text);
    }
    rewrite(header, toks, mutated).map(|(text, _)| text)
}

fn rewrite(
    header: String,
    toks: Vec<Tok>,
    mutated: HashSet<String>,
) -> Res<(String, HashSet<String>)> {
    let globals = [
        ("gl_Position", Ty::Num(Kind::Float, 4)),
        ("gl_FragCoord", Ty::Num(Kind::Float, 4)),
        ("gl_PointCoord", Ty::Num(Kind::Float, 2)),
        ("gl_PointSize", FLOAT),
        ("gl_FragDepth", FLOAT),
        ("gl_FrontFacing", BOOL),
        ("gl_VertexIndex", INT),
        ("gl_InstanceIndex", INT),
    ];
    let mut rw = Rewriter {
        t: toks,
        i: 0,
        scopes: vec![
            globals
                .into_iter()
                .map(|(n, t)| (n.to_string(), (t, false)))
                .collect(),
        ],
        funcs: HashMap::new(),
        structs: HashMap::new(),
        ret: Ty::Void,
        out: header,
        inputs: HashSet::new(),
        mutated,
        input_copies: String::new(),
    };
    while rw.i < rw.t.len() {
        rw.top_level()?;
    }
    Ok((rw.out, rw.mutated))
}

fn cast(e: Expr, to: &Ty) -> Expr {
    if e.ty == *to {
        return e;
    }
    let Expr { s, ty, cst, .. } = e;
    let same = |s: String, ty: Ty| Expr::new(s, ty, cst);
    match (&ty, to) {
        (&Ty::Num(k1, n1), &Ty::Num(k2, n2)) => {
            if n1 > n2 {
                let s = format!("{s}.{}", &"xyzw"[..n2 as usize]);
                return cast(same(s, Ty::Num(k1, n2)), to);
            }
            if n1 < n2 {
                if n1 != 1 {
                    return same(s, ty);
                }
                let scalar = cast(same(s, ty), &Ty::Num(k2, 1));
                return same(format!("{}({})", to.glsl(), scalar.s), to.clone());
            }
            let int_literal = s.bytes().all(|c| c.is_ascii_digit());
            let s = match k2 {
                Kind::Float if int_literal => format!("{s}.0"),
                Kind::Uint if int_literal => format!("{s}u"),
                Kind::Bool if n1 == 1 => match k1 {
                    Kind::Float => format!("({s} != 0.0)"),
                    Kind::Uint => format!("({s} != 0u)"),
                    _ => format!("({s} != 0)"),
                },
                Kind::Bool => {
                    let zero = cast(Expr::new("0", INT, true), &ty).s;
                    format!("notEqual({s}, {zero})")
                }
                _ => format!("{}({s})", to.glsl()),
            };
            same(s, to.clone())
        }
        (&Ty::Mat(c1, r1), &Ty::Mat(c2, r2)) if c1 >= c2 && r1 >= r2 => {
            same(format!("{}({s})", to.glsl()), to.clone())
        }
        _ => same(s, ty),
    }
}

/// Implicit-conversion cost used to pick a function overload (`None` = not convertible).
fn cost(from: &Ty, to: &Ty) -> Option<u32> {
    if from == to {
        return Some(0);
    }
    match (from, to) {
        (Ty::Unknown, _) | (_, Ty::Unknown) => Some(1),
        (&Ty::Num(k1, n1), &Ty::Num(k2, n2)) => {
            let kind = match (k1, k2) {
                (a, b) if a == b => 0,
                (a, b) if a < b => 1,
                _ => 3,
            };
            match (n1, n2) {
                (a, b) if a == b => Some(kind),
                (1, _) => Some(kind + 4),
                (a, b) if a > b => Some(kind + 8 + u32::from(a - b)),
                _ => None,
            }
        }
        (&Ty::Mat(c1, r1), &Ty::Mat(c2, r2)) if c1 >= c2 && r1 >= r2 => Some(8),
        (Ty::Array(a, _), Ty::Array(b, _)) if a == b => Some(1),
        _ => None,
    }
}

fn unify(tys: &[&Ty]) -> Option<(Kind, u8)> {
    let mut kind = Kind::Bool;
    let mut n = 1;
    for t in tys {
        let &&Ty::Num(k, m) = t else { return None };
        kind = kind.max(k);
        if m > 1 {
            n = if n == 1 { m } else { n.min(m) };
        }
    }
    Some((kind, n))
}

fn is_qualifier(s: &str) -> bool {
    matches!(
        s,
        "const"
            | "highp"
            | "mediump"
            | "lowp"
            | "static"
            | "precise"
            | "in"
            | "out"
            | "inout"
            | "uniform"
            | "buffer"
            | "readonly"
            | "flat"
            | "smooth"
            | "noperspective"
            | "centroid"
            | "invariant"
    )
}

impl Rewriter {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }

    fn is(&self, p: &str) -> bool {
        matches!(self.peek(), Some(Tok::P(x)) if *x == p)
    }

    fn is_id(&self, id: &str) -> bool {
        matches!(self.peek(), Some(Tok::Id(x)) if x == id)
    }

    fn eat(&mut self, p: &str) -> bool {
        let hit = self.is(p);
        self.i += usize::from(hit);
        hit
    }

    fn eat_id(&mut self, id: &str) -> bool {
        let hit = self.is_id(id);
        self.i += usize::from(hit);
        hit
    }

    fn expect(&mut self, p: &str) -> Res<()> {
        if self.eat(p) {
            return Ok(());
        }
        let near: Vec<_> = self.t[self.i.saturating_sub(6)..self.t.len().min(self.i + 4)]
            .iter()
            .map(|t| match t {
                Tok::Id(s) | Tok::Num(s) | Tok::Dir(s) => s.as_str(),
                Tok::P(p) => p,
            })
            .collect();
        Err(format!("expected `{p}` near `{}`", near.join(" ")))
    }

    fn ident(&mut self) -> Res<String> {
        match self.peek() {
            Some(Tok::Id(s)) => {
                let s = s.clone();
                self.i += 1;
                Ok(s)
            }
            other => Err(format!("expected identifier, found {other:?}")),
        }
    }

    fn type_of_name(&self, name: &str) -> Option<Ty> {
        if self.structs.contains_key(name) {
            return Some(Ty::Named(name.to_string()));
        }
        Ty::parse(name)
    }

    fn declare(&mut self, name: &str, ty: Ty, cst: bool) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), (ty, cst));
        }
    }

    fn lookup(&self, name: &str) -> (Ty, bool) {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name).cloned())
            .unwrap_or((Ty::Unknown, false))
    }

    /// Copies a balanced `( ... )` group verbatim.
    fn raw_parens(&mut self) -> Res<String> {
        let mut s = String::new();
        let mut depth = 0;
        loop {
            let tok = self.peek().ok_or("unterminated group")?.clone();
            self.i += 1;
            match &tok {
                Tok::P(p) => {
                    depth += i32::from(*p == "(") - i32::from(*p == ")");
                    s.push_str(p);
                }
                Tok::Id(x) | Tok::Num(x) => {
                    s.push_str(x);
                    s.push(' ');
                }
                Tok::Dir(_) => {}
            }
            if depth == 0 {
                return Ok(s);
            }
        }
    }

    fn array_suffixes(&mut self, mut ty: Ty) -> Res<Ty> {
        while self.eat("[") {
            let size = if self.is("]") {
                None
            } else {
                Some(cast(self.ternary()?, &INT).s)
            };
            self.expect("]")?;
            ty = Ty::Array(Box::new(ty), size);
        }
        Ok(ty)
    }

    fn top_level(&mut self) -> Res<()> {
        if self.eat(";") {
            return Ok(());
        }
        if self.eat_id("precision") {
            while !self.eat(";") {
                self.i += 1;
                if self.i >= self.t.len() {
                    return Err("unterminated precision statement".into());
                }
            }
            return Ok(());
        }
        if self.is_id("struct") {
            return self.struct_decl();
        }
        let mut quals = String::new();
        if self.eat_id("layout") {
            quals = format!("layout{} ", self.raw_parens()?);
        }
        let start = self.i;
        while matches!(self.peek(), Some(Tok::Id(q)) if is_qualifier(q)) {
            self.i += 1;
        }
        // Interface block: `uniform Name { members };`
        if self.i > start && matches!(self.t.get(self.i + 1), Some(Tok::P("{"))) {
            for q in &self.t[start..self.i] {
                if let Tok::Id(q) = q {
                    let _ = write!(quals, "{q} ");
                }
            }
            let name = self.ident()?;
            self.expect("{")?;
            let mut body = String::new();
            while !self.eat("}") {
                let (member, ty) = self.member()?;
                let _ = writeln!(body, "    {}", decl_text(&member, &ty, true));
                self.declare(&member, ty, false);
            }
            self.expect(";")?;
            let _ = writeln!(self.out, "{quals}{name} {{\n{body}}};");
            return Ok(());
        }
        self.i = start;
        let is_function = {
            let mut j = start;
            while matches!(self.t.get(j), Some(Tok::Id(q)) if is_qualifier(q)) {
                j += 1;
            }
            matches!(self.t.get(j + 1), Some(Tok::Id(_)))
                && matches!(self.t.get(j + 2), Some(Tok::P("(")))
        };
        if is_function {
            return self.function();
        }
        let is_input = matches!(self.peek(), Some(Tok::Id(q)) if q == "in");
        let decl = self.declaration(true)?;
        self.expect(";")?;
        if is_input
            && let Some(name) = decl.rsplit(' ').next().map(ToString::to_string)
            && !name.contains('[')
        {
            if self.mutated.contains(&name) {
                let ty = self.lookup(&name).0.glsl();
                let _ = writeln!(self.out, "{quals}in {ty} _we_in_{name};\n{ty} {name};");
                let _ = writeln!(self.input_copies, "{name} = _we_in_{name};");
                return Ok(());
            }
            self.inputs.insert(name);
        }
        let _ = writeln!(self.out, "{quals}{decl};");
        Ok(())
    }

    /// Records writes to stage inputs so the next pass can shadow them.
    fn note_write(&mut self, lvalue: &str) {
        let root = lvalue.split(['.', '[']).next().unwrap_or("");
        let shadowed = self.scopes.iter().skip(1).any(|s| s.contains_key(root));
        if !shadowed && self.inputs.contains(root) {
            self.mutated.insert(root.to_string());
        }
    }

    fn member(&mut self) -> Res<(String, Ty)> {
        while matches!(self.peek(), Some(Tok::Id(q)) if is_qualifier(q)) {
            self.i += 1;
        }
        let tn = self.ident()?;
        let base = self
            .type_of_name(&tn)
            .ok_or_else(|| format!("unknown type `{tn}`"))?;
        let name = self.ident()?;
        let ty = self.array_suffixes(base)?;
        self.expect(";")?;
        Ok((name, ty))
    }

    fn struct_decl(&mut self) -> Res<()> {
        self.i += 1;
        let name = self.ident()?;
        self.expect("{")?;
        let mut fields = Vec::new();
        let mut body = String::new();
        while !self.eat("}") {
            let (member, ty) = self.member()?;
            let _ = writeln!(body, "    {}", decl_text(&member, &ty, true));
            fields.push((member, ty));
        }
        self.expect(";")?;
        let _ = writeln!(self.out, "struct {name} {{\n{body}}};");
        self.structs.insert(name, fields);
        Ok(())
    }

    fn function(&mut self) -> Res<()> {
        while matches!(self.peek(), Some(Tok::Id(q)) if is_qualifier(q)) {
            self.i += 1;
        }
        let tn = self.ident()?;
        let ret = self
            .type_of_name(&tn)
            .ok_or_else(|| format!("unknown return type `{tn}`"))?;
        let name = self.ident()?;
        self.expect("(")?;
        let mut params = Vec::new();
        let mut texts = Vec::new();
        let mut scope = HashMap::new();
        if self.is_id("void") {
            self.i += 1;
        }
        while !self.eat(")") {
            let mut quals = String::new();
            let mut out = false;
            while let Some(Tok::Id(q)) = self
                .peek()
                .filter(|t| matches!(t, Tok::Id(q) if is_qualifier(q)))
            {
                out |= matches!(q.as_str(), "out" | "inout");
                if matches!(q.as_str(), "in" | "out" | "inout") {
                    let _ = write!(quals, "{q} ");
                }
                self.i += 1;
            }
            let tn = self.ident()?;
            let base = self
                .type_of_name(&tn)
                .ok_or_else(|| format!("unknown parameter type `{tn}`"))?;
            let base = self.array_suffixes(base)?;
            let pname = match self.peek() {
                Some(Tok::Id(_)) => self.ident()?,
                _ => format!("_we_unused{}", params.len()),
            };
            let ty = self.array_suffixes(base)?;
            texts.push(format!("{quals}{}", decl_text(&pname, &ty, false)));
            scope.insert(pname, (ty.clone(), false));
            params.push(Param { ty, out });
            if !self.eat(",") && !self.is(")") {
                return self.expect(")");
            }
        }
        let head = format!("{} {name}({})", ret.glsl(), texts.join(", "));
        let is_main = name == "main";
        self.funcs.entry(name).or_default().push(Sig {
            ret: ret.clone(),
            params,
        });
        if self.eat(";") {
            let _ = writeln!(self.out, "{head};");
            return Ok(());
        }
        self.scopes.push(scope);
        self.ret = ret;
        let _ = write!(self.out, "{head} ");
        if is_main && !self.input_copies.is_empty() {
            let _ = write!(self.out, "{{\n{}", self.input_copies);
            self.block()?;
            self.out.push_str("}\n");
        } else {
            self.block()?;
        }
        self.scopes.pop();
        Ok(())
    }

    fn block(&mut self) -> Res<()> {
        self.expect("{")?;
        self.out.push_str("{\n");
        self.scopes.push(HashMap::new());
        while !self.eat("}") {
            if self.i >= self.t.len() {
                return Err("unterminated block".into());
            }
            self.statement()?;
        }
        self.scopes.pop();
        self.out.push_str("}\n");
        Ok(())
    }

    fn at_declaration(&self) -> bool {
        match (self.peek(), self.t.get(self.i + 1)) {
            (Some(Tok::Id(q)), _) if is_qualifier(q) => true,
            (Some(Tok::Id(t)), Some(Tok::Id(_))) => self.type_of_name(t).is_some(),
            (Some(Tok::Id(t)), Some(Tok::P("["))) => {
                // `float[4] name` rather than the constructor `float[4](...)`.
                let mut j = self.i + 1;
                while j < self.t.len() && self.t[j] != Tok::P("]") {
                    j += 1;
                }
                self.type_of_name(t).is_some() && matches!(self.t.get(j + 1), Some(Tok::Id(_)))
            }
            _ => false,
        }
    }

    fn condition(&mut self) -> Res<String> {
        self.expect("(")?;
        let c = cast(self.expression()?, &BOOL);
        self.expect(")")?;
        Ok(c.s)
    }

    fn statement(&mut self) -> Res<()> {
        if self.is("{") {
            return self.block();
        }
        if self.eat(";") {
            return Ok(());
        }
        let keyword = match self.peek() {
            Some(Tok::Id(k)) => k.clone(),
            _ => String::new(),
        };
        match keyword.as_str() {
            "if" => {
                self.i += 1;
                let c = self.condition()?;
                let _ = write!(self.out, "if ({c}) ");
                self.nested()?;
                if self.eat_id("else") {
                    self.out.push_str("else ");
                    self.nested()?;
                }
            }
            "while" => {
                self.i += 1;
                let c = self.condition()?;
                let _ = write!(self.out, "while ({c}) ");
                self.nested()?;
            }
            "do" => {
                self.i += 1;
                self.out.push_str("do ");
                self.nested()?;
                if !self.eat_id("while") {
                    return Err("expected `while` after `do` body".into());
                }
                let c = self.condition()?;
                self.expect(";")?;
                let _ = writeln!(self.out, "while ({c});");
            }
            "for" => {
                self.i += 1;
                self.expect("(")?;
                self.scopes.push(HashMap::new());
                let init = if self.is(";") {
                    String::new()
                } else if self.at_declaration() {
                    self.declaration(false)?
                } else {
                    self.expression()?.s
                };
                self.expect(";")?;
                let cond = if self.is(";") {
                    "true".to_string()
                } else {
                    cast(self.expression()?, &BOOL).s
                };
                self.expect(";")?;
                let step = if self.is(")") {
                    String::new()
                } else {
                    self.expression()?.s
                };
                self.expect(")")?;
                let _ = write!(self.out, "for ({init}; {cond}; {step}) ");
                self.nested()?;
                self.scopes.pop();
            }
            "switch" => {
                self.i += 1;
                self.expect("(")?;
                let e = cast(self.expression()?, &INT);
                self.expect(")")?;
                let _ = write!(self.out, "switch ({}) ", e.s);
                self.block()?;
            }
            "case" => {
                self.i += 1;
                let e = self.ternary()?;
                self.expect(":")?;
                let _ = writeln!(self.out, "case {}:", e.s);
            }
            "default" => {
                self.i += 1;
                self.expect(":")?;
                self.out.push_str("default:\n");
            }
            "return" => {
                self.i += 1;
                if self.eat(";") {
                    self.out.push_str("return;\n");
                } else {
                    let ret = self.ret.clone();
                    let e = cast(self.expression()?, &ret);
                    self.expect(";")?;
                    let _ = writeln!(self.out, "return {};", e.s);
                }
            }
            "break" | "continue" | "discard" => {
                self.i += 1;
                self.expect(";")?;
                let _ = writeln!(self.out, "{keyword};");
            }
            _ => {
                let s = if self.at_declaration() {
                    self.declaration(true)?
                } else {
                    self.expression()?.s
                };
                self.expect(";")?;
                let _ = writeln!(self.out, "{s};");
            }
        }
        Ok(())
    }

    /// Body of `if` / loops: always braced so split statements stay together.
    fn nested(&mut self) -> Res<()> {
        if self.is("{") {
            return self.block();
        }
        self.out.push_str("{\n");
        self.scopes.push(HashMap::new());
        self.statement()?;
        self.scopes.pop();
        self.out.push_str("}\n");
        Ok(())
    }

    /// `split` emits one statement per declarator: `naga` gives every name in
    /// `float color[4], f;` the array type of the first.
    fn declaration(&mut self, split: bool) -> Res<String> {
        let mut quals = String::new();
        let mut is_const = false;
        while let Some(Tok::Id(q)) = self.peek() {
            if !is_qualifier(q) {
                break;
            }
            match q.as_str() {
                "const" => is_const = true,
                "static" | "precise" | "highp" | "mediump" | "lowp" | "invariant" => {}
                _ => {
                    let _ = write!(quals, "{q} ");
                }
            }
            self.i += 1;
        }
        let tn = self.ident()?;
        let base = self
            .type_of_name(&tn)
            .ok_or_else(|| format!("unknown type `{tn}`"))?;
        let base = self.array_suffixes(base)?;
        let mut parts: Vec<(String, Ty, Option<Expr>)> = Vec::new();
        loop {
            let name = self.ident()?;
            let mut ty = self.array_suffixes(base.clone())?;
            let mut init = None;
            if self.eat("=") {
                let e = if self.is("{") {
                    self.init_list(&mut ty)?
                } else {
                    self.assignment()?
                };
                if let (Ty::Array(_, size @ None), Ty::Array(_, Some(n))) = (&mut ty, &e.ty) {
                    *size = Some(n.clone());
                }
                init = Some(cast(e, &ty));
            }
            let cst = is_const && init.as_ref().is_some_and(|e| e.cst);
            self.declare(&name, ty.clone(), cst);
            parts.push((name, ty, init));
            if !self.eat(",") {
                break;
            }
        }
        // HLSL allows `const` locals with runtime initializers; GLSL constants must fold.
        if is_const && parts.iter().all(|p| p.2.as_ref().is_some_and(|e| e.cst)) {
            quals.insert_str(0, "const ");
        }
        let mut text = quals.clone();
        for (i, (name, ty, init)) in parts.iter().enumerate() {
            let full = decl_text(name, ty, false);
            if i == 0 {
                text.push_str(&full);
            } else if split {
                let _ = write!(text, ";\n{quals}{full}");
            } else {
                let bare = full.split_once(' ').map_or(full.as_str(), |x| x.1);
                let _ = write!(text, ", {bare}");
            }
            if let Some(e) = init {
                let _ = write!(text, " = {}", e.s);
            }
        }
        Ok(text)
    }

    fn init_list(&mut self, ty: &mut Ty) -> Res<Expr> {
        self.expect("{")?;
        let mut items = Vec::new();
        while !self.eat("}") {
            let e = if self.is("{") {
                let mut inner = match ty {
                    Ty::Array(t, _) => (**t).clone(),
                    _ => Ty::Unknown,
                };
                self.init_list(&mut inner)?
            } else {
                self.assignment()?
            };
            items.push(e);
            if !self.eat(",") && !self.is("}") {
                self.expect("}")?;
            }
        }
        if let Ty::Array(_, size @ None) = ty {
            *size = Some(items.len().to_string());
        }
        Ok(self.construct(ty, items))
    }

    fn expression(&mut self) -> Res<Expr> {
        let mut e = self.assignment()?;
        while self.eat(",") {
            let r = self.assignment()?;
            e = Expr::new(format!("{}, {}", e.s, r.s), r.ty, false);
        }
        Ok(e)
    }

    fn assignment(&mut self) -> Res<Expr> {
        let lhs = self.ternary()?;
        let Some(&Tok::P(op)) = self.peek() else {
            return Ok(lhs);
        };
        if op == "=" {
            self.i += 1;
            self.note_write(&lhs.s);
            let rhs = cast(self.assignment()?, &lhs.ty);
            return Ok(Expr::new(format!("{} = {}", lhs.s, rhs.s), lhs.ty, false));
        }
        let Some(bin) = op
            .strip_suffix('=')
            .filter(|b| !b.is_empty() && !matches!(*b, "=" | "!" | "<" | ">"))
        else {
            return Ok(lhs);
        };
        self.i += 1;
        self.note_write(&lhs.s);
        let rhs = self.assignment()?;
        let direct = match (&lhs.ty, &rhs.ty) {
            (&Ty::Num(k1, n1), &Ty::Num(_, n2)) => {
                // `int *= float` must compute in float before truncating back.
                (k1 == Kind::Float && bin != "%" && (n1 > 1 || n2 == 1))
                    .then(|| cast(rhs.clone(), &Ty::Num(k1, n2.min(n1))))
            }
            _ => Some(rhs.clone()),
        };
        let ty = lhs.ty.clone();
        let s = if let Some(r) = direct {
            format!("{} {op} {}", lhs.s, r.s)
        } else {
            let value = cast(binary_op(bin, lhs.clone(), rhs), &ty);
            format!("{} = {}", lhs.s, value.s)
        };
        Ok(Expr::new(s, ty, false))
    }

    fn ternary(&mut self) -> Res<Expr> {
        let c = self.binary(0)?;
        if !self.eat("?") {
            return Ok(c);
        }
        let mut a = self.assignment()?;
        self.expect(":")?;
        let mut b = self.assignment()?;
        if let Some((k, n)) = unify(&[&a.ty, &b.ty]) {
            a = cast(a, &Ty::Num(k, n));
            b = cast(b, &Ty::Num(k, n));
        }
        let c = cast(c, &BOOL);
        let cst = c.cst && a.cst && b.cst;
        Ok(Expr::new(
            format!("({} ? {} : {})", c.s, a.s, b.s),
            a.ty,
            cst,
        ))
    }

    fn binary(&mut self, min: u8) -> Res<Expr> {
        let mut lhs = self.unary()?;
        while let Some(&Tok::P(op)) = self.peek() {
            let prec = match op {
                "||" => 1,
                "^^" => 2,
                "&&" => 3,
                "|" => 4,
                "^" => 5,
                "&" => 6,
                "==" | "!=" => 7,
                "<" | ">" | "<=" | ">=" => 8,
                "<<" | ">>" => 9,
                "+" | "-" => 10,
                "*" | "/" | "%" => 11,
                _ => break,
            };
            if prec <= min {
                break;
            }
            self.i += 1;
            let rhs = self.binary(prec)?;
            lhs = binary_op(op, lhs, rhs);
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Res<Expr> {
        if let Some(&Tok::P(op @ ("+" | "-" | "!" | "~" | "++" | "--"))) = self.peek() {
            self.i += 1;
            let mut e = self.unary()?;
            match op {
                "+" => return Ok(e),
                "!" => e = cast(e, &BOOL),
                "-" => {
                    if let Ty::Num(Kind::Bool, n) = e.ty {
                        e = cast(e, &Ty::Num(Kind::Int, n));
                    }
                }
                _ => {}
            }
            let s = match op {
                "++" | "--" => format!("{op}{}", e.s),
                _ => format!("({op}{})", e.s),
            };
            return Ok(Expr::new(s, e.ty, e.cst && !matches!(op, "++" | "--")));
        }
        let e = self.primary()?;
        self.postfix(e)
    }

    fn postfix(&mut self, mut e: Expr) -> Res<Expr> {
        loop {
            if self.eat("[") {
                let idx = cast(self.expression()?, &INT);
                self.expect("]")?;
                let cst = e.cst && idx.cst;
                e = match &e.ty {
                    Ty::Array(t, _) => {
                        let mut r = Expr::new(format!("{}[{}]", e.s, idx.s), (**t).clone(), cst);
                        r.elem = Some((e.s.clone(), idx.s));
                        r
                    }
                    &Ty::Num(k, n) if n > 1 => {
                        Expr::new(format!("{}[{}]", e.s, idx.s), Ty::Num(k, 1), cst)
                    }
                    // `spectrum[i / 4][i % 4]` on a flat scalar array.
                    Ty::Num(k, _) if e.elem.is_some() => {
                        let (arr, i) = e.elem.clone().unwrap_or_default();
                        Expr::new(format!("{arr}[({i} * 4 + {})]", idx.s), Ty::Num(*k, 1), cst)
                    }
                    &Ty::Mat(_, r) => {
                        Expr::new(format!("{}[{}]", e.s, idx.s), Ty::Num(Kind::Float, r), cst)
                    }
                    _ => Expr::new(format!("{}[{}]", e.s, idx.s), Ty::Unknown, false),
                };
            } else if self.eat(".") {
                let field = self.ident()?;
                if self.is("(") {
                    let args = self.raw_parens()?;
                    e = Expr::new(format!("{}.{field}{args}", e.s), INT, false);
                    continue;
                }
                e = match &e.ty {
                    Ty::Num(k, 1) => {
                        let n = field.len().min(4) as u8;
                        cast(Expr::new(e.s.clone(), e.ty.clone(), e.cst), &Ty::Num(*k, n))
                    }
                    Ty::Num(k, _) => {
                        let ty = Ty::Num(*k, field.len().min(4) as u8);
                        Expr::new(format!("{}.{field}", e.s), ty, e.cst)
                    }
                    Ty::Named(st) => {
                        let ty = self
                            .structs
                            .get(st)
                            .and_then(|f| f.iter().find(|(n, _)| *n == field))
                            .map_or(Ty::Unknown, |(_, t)| t.clone());
                        Expr::new(format!("{}.{field}", e.s), ty, false)
                    }
                    _ => Expr::new(format!("{}.{field}", e.s), Ty::Unknown, false),
                };
            } else if self.is("++") || self.is("--") {
                let op = if self.is("++") { "++" } else { "--" };
                self.i += 1;
                e = Expr::new(format!("{}{op}", e.s), e.ty, false);
            } else {
                return Ok(e);
            }
        }
    }

    fn arguments(&mut self) -> Res<Vec<Expr>> {
        self.expect("(")?;
        let mut args = Vec::new();
        if self.eat(")") {
            return Ok(args);
        }
        if self.is_id("void") {
            self.i += 1;
        }
        while !self.is(")") {
            args.push(self.assignment()?);
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")")?;
        Ok(args)
    }

    fn primary(&mut self) -> Res<Expr> {
        let tok = self.peek().ok_or("unexpected end of shader")?.clone();
        self.i += 1;
        match tok {
            Tok::Num(n) => {
                let ty = if n.ends_with('u') {
                    Ty::Num(Kind::Uint, 1)
                } else if !n.starts_with("0x")
                    && !n.starts_with("0X")
                    && n.contains(['.', 'e', 'E'])
                {
                    FLOAT
                } else {
                    INT
                };
                Ok(Expr::new(n, ty, true))
            }
            Tok::P("(") => {
                // C-style cast: `(vec3)value`.
                if let (Some(Tok::Id(t)), Some(Tok::P(")"))) = (self.peek(), self.t.get(self.i + 1))
                    && let Some(ty) = Ty::parse(t)
                {
                    self.i += 2;
                    let e = self.unary()?;
                    return Ok(self.construct(&ty, vec![e]));
                }
                let e = self.expression()?;
                self.expect(")")?;
                Ok(Expr::new(format!("({})", e.s), e.ty, e.cst))
            }
            Tok::Id(id) => {
                if id == "true" || id == "false" {
                    return Ok(Expr::new(id, BOOL, true));
                }
                if self.is("(") {
                    if let Some(ty) = self.type_of_name(&id) {
                        let args = self.arguments()?;
                        return Ok(self.construct(&ty, args));
                    }
                    let args = self.arguments()?;
                    return Ok(self.call(&id, args));
                }
                if self.is("[")
                    && self.lookup(&id).0 == Ty::Unknown
                    && let Some(base) = self.type_of_name(&id)
                {
                    let mut ty = self.array_suffixes(base)?;
                    let args = self.arguments()?;
                    if let Ty::Array(_, size @ None) = &mut ty {
                        *size = Some(args.len().to_string());
                    }
                    return Ok(self.construct(&ty, args));
                }
                let (ty, cst) = self.lookup(&id);
                Ok(Expr::new(id, ty, cst))
            }
            other => Err(format!("unexpected token {other:?}")),
        }
    }

    fn construct(&self, ty: &Ty, args: Vec<Expr>) -> Expr {
        let cst = args.iter().all(|a| a.cst);
        let args: Vec<Expr> = match ty {
            &Ty::Num(_, _) if args.len() == 1 && matches!(args[0].ty, Ty::Num(..)) => {
                let e = args.into_iter().next();
                let Some(e) = e else {
                    return Expr::new(String::new(), Ty::Unknown, false);
                };
                let grown =
                    matches!((&e.ty, ty), (Ty::Num(_, a), Ty::Num(_, b)) if a > &1 && a < b);
                if !grown {
                    return cast(e, ty);
                }
                vec![e]
            }
            &Ty::Num(k, n) => {
                let mut room = n;
                args.into_iter()
                    .map(|a| match a.ty {
                        Ty::Num(_, m) if room > 0 => {
                            let take = m.min(room);
                            room -= take;
                            cast(a, &Ty::Num(k, take))
                        }
                        _ => a,
                    })
                    .collect()
            }
            Ty::Mat(..) => args
                .into_iter()
                .map(|a| match a.ty {
                    Ty::Num(_, m) => cast(a, &Ty::Num(Kind::Float, m)),
                    _ => a,
                })
                .collect(),
            Ty::Array(t, _) => args.into_iter().map(|a| cast(a, t)).collect(),
            Ty::Named(st) => match self.structs.get(st) {
                Some(fields) => args
                    .into_iter()
                    .zip(fields)
                    .map(|(a, (_, t))| cast(a, t))
                    .collect(),
                None => args,
            },
            _ => args,
        };
        Expr::new(format!("{}({})", ty.glsl(), join(&args)), ty.clone(), cst)
    }

    fn call(&self, name: &str, args: Vec<Expr>) -> Expr {
        let best = self
            .funcs
            .get(name)
            .into_iter()
            .flatten()
            .filter(|s| s.params.len() == args.len())
            .filter_map(|s| {
                let total: Option<u32> = s
                    .params
                    .iter()
                    .zip(&args)
                    .map(|(p, a)| cost(&a.ty, &p.ty))
                    .sum();
                total.map(|c| (c, s))
            })
            .min_by_key(|(c, _)| *c);
        if !matches!(best, Some((0, _)))
            && let Some(e) = builtin(name, &args)
        {
            return e;
        }
        if let Some((_, sig)) = best {
            let args: Vec<Expr> = args
                .into_iter()
                .zip(&sig.params)
                .map(|(a, p)| if p.out { a } else { cast(a, &p.ty) })
                .collect();
            return Expr::new(format!("{name}({})", join(&args)), sig.ret.clone(), false);
        }
        Expr::new(format!("{name}({})", join(&args)), Ty::Unknown, false)
    }
}

fn join(args: &[Expr]) -> String {
    args.iter()
        .map(|a| a.s.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn decl_text(name: &str, ty: &Ty, member: bool) -> String {
    let mut suffix = String::new();
    let mut base = ty;
    while let Ty::Array(t, n) = base {
        let _ = write!(suffix, "[{}]", n.as_deref().unwrap_or(""));
        base = t;
    }
    let end = if member { ";" } else { "" };
    format!("{} {name}{suffix}{end}", base.glsl())
}

fn binary_op(op: &str, a: Expr, b: Expr) -> Expr {
    let cst = a.cst && b.cst;
    let plain = |a: &Expr, b: &Expr, ty: Ty| Expr::new(format!("({} {op} {})", a.s, b.s), ty, cst);
    if matches!(op, "&&" | "||" | "^^") {
        return plain(&cast(a, &BOOL), &cast(b, &BOOL), BOOL);
    }
    let Some((k, n)) = unify(&[&a.ty, &b.ty]) else {
        let float_vec = |n: u8| Ty::Num(Kind::Float, n);
        let compare = matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=");
        return match (a.ty.clone(), b.ty.clone()) {
            _ if compare => plain(&a, &b, BOOL),
            (m @ Ty::Mat(..), Ty::Num(_, 1)) => plain(&a, &cast(b, &FLOAT), m),
            (Ty::Num(_, 1), m @ Ty::Mat(..)) => plain(&cast(a, &FLOAT), &b, m),
            (Ty::Mat(c, r), Ty::Num(..)) if op == "*" => {
                plain(&a, &cast(b, &float_vec(c)), float_vec(r))
            }
            (Ty::Num(..), Ty::Mat(c, r)) if op == "*" => {
                plain(&cast(a, &float_vec(r)), &b, float_vec(c))
            }
            (Ty::Mat(_, r), Ty::Mat(c, _)) if op == "*" => plain(&a, &b, Ty::Mat(c, r)),
            (m @ Ty::Mat(..), Ty::Mat(..)) => plain(&a, &b, m),
            _ => plain(&a, &b, Ty::Unknown),
        };
    };
    let full = Ty::Num(k, n);
    match op {
        "==" | "!=" => {
            let (a, b) = (cast(a, &full), cast(b, &full));
            plain(&a, &b, BOOL)
        }
        "<" | ">" | "<=" | ">=" => {
            let full = Ty::Num(k.max(Kind::Int), n);
            let (a, b) = (cast(a, &full), cast(b, &full));
            if n == 1 {
                return plain(&a, &b, BOOL);
            }
            let f = match op {
                "<" => "lessThan",
                ">" => "greaterThan",
                "<=" => "lessThanEqual",
                _ => "greaterThanEqual",
            };
            Expr::new(
                format!("{f}({}, {})", a.s, b.s),
                Ty::Num(Kind::Bool, n),
                cst,
            )
        }
        "%" | "&" | "|" | "^" | "<<" | ">>" => {
            let k = k.max(Kind::Int);
            if k == Kind::Float && op == "%" {
                let full = Ty::Num(k, n);
                let (a, b) = (cast(a, &full).s, cast(b, &full).s);
                return Expr::new(format!("({a} - {b} * trunc({a} / {b}))"), full, cst);
            }
            let full = Ty::Num(if k == Kind::Float { Kind::Int } else { k }, n);
            plain(&cast(a, &full), &cast(b, &full), full)
        }
        _ => {
            let k = k.max(Kind::Int);
            let fit = |e: Expr| {
                let m = if matches!(e.ty, Ty::Num(_, 1)) { 1 } else { n };
                cast(e, &Ty::Num(k, m))
            };
            plain(&fit(a), &fit(b), Ty::Num(k, n))
        }
    }
}

/// Applies HLSL intrinsic argument promotion for GLSL builtins.
fn builtin(name: &str, args: &[Expr]) -> Option<Expr> {
    let cst = args.iter().all(|a| a.cst);
    let float_vec = |n: u8| Ty::Num(Kind::Float, n);
    let build = |args: &[Expr], ty: Ty| Expr::new(format!("{name}({})", join(args)), ty, cst);
    let all = |args: &[Expr], ty: &Ty| -> Vec<Expr> {
        args.iter().map(|a| cast(a.clone(), ty)).collect()
    };

    if name.starts_with("texture") || name == "texelFetch" {
        let sampler = args.first()?;
        let Ty::Named(kind) = &sampler.ty else {
            return None;
        };
        let dims = if kind.contains("Cube") || kind.contains("Shadow") {
            3
        } else {
            2
        };
        let ints = matches!(name, "texelFetch" | "textureSize");
        let mut out = vec![sampler.clone()];
        for (i, a) in args.iter().enumerate().skip(1) {
            let k = if ints { Kind::Int } else { Kind::Float };
            let coord = (i == 1 && name != "textureSize") || (name == "textureGrad" && i > 1);
            out.push(cast(a.clone(), &Ty::Num(k, if coord { dims } else { 1 })));
        }
        let ret = match name {
            "textureSize" => Ty::Num(Kind::Int, 2),
            _ if kind.contains("Shadow") => FLOAT,
            _ => float_vec(4),
        };
        return Some(build(&out, ret));
    }

    let tys: Vec<&Ty> = args.iter().map(|a| &a.ty).collect();
    let arity = match name {
        "sin" | "cos" | "tan" | "asin" | "acos" | "sinh" | "cosh" | "tanh" | "asinh" | "acosh"
        | "atanh" | "exp" | "log" | "exp2" | "log2" | "sqrt" | "inversesqrt" | "abs" | "sign"
        | "floor" | "ceil" | "trunc" | "round" | "fract" | "degrees" | "radians" | "dFdx"
        | "dFdy" | "fwidth" => 1..=1,
        "atan" => 1..=2,
        "pow" | "mod" | "min" | "max" | "step" => 2..=2,
        "clamp" | "mix" | "smoothstep" | "fma" => 3..=3,
        _ => 0..=0,
    };
    if arity.contains(&args.len()) && !args.is_empty() {
        let (k, n) = unify(&tys)?;
        let int_ok = matches!(name, "abs" | "sign" | "min" | "max" | "clamp");
        let k = if int_ok && k != Kind::Float {
            k.max(Kind::Int)
        } else {
            Kind::Float
        };
        let ty = Ty::Num(k, n);
        return Some(build(&all(args, &ty), ty));
    }

    match (name, args.len()) {
        // HLSL `mul` also multiplies scalars and dots two vectors.
        ("mul", 2) if tys.iter().any(|t| matches!(t, Ty::Num(_, 1))) => {
            Some(binary_op("*", args[0].clone(), args[1].clone()))
        }
        ("mul", 2) if tys.iter().all(|t| matches!(t, Ty::Num(..))) => builtin("dot", args),
        ("length" | "normalize", 1) | ("distance" | "dot" | "reflect", 2) => {
            let (_, n) = unify(&tys)?;
            let a = all(args, &float_vec(n));
            if n == 1 {
                let s = match name {
                    "length" => format!("abs({})", a[0].s),
                    "normalize" => format!("sign({})", a[0].s),
                    "distance" => format!("abs({} - {})", a[0].s, a[1].s),
                    "dot" => format!("({} * {})", a[0].s, a[1].s),
                    _ => return None,
                };
                return Some(Expr::new(s, FLOAT, cst));
            }
            let ty = if matches!(name, "normalize" | "reflect") {
                float_vec(n)
            } else {
                FLOAT
            };
            Some(build(&a, ty))
        }
        ("refract", 3) => {
            let (_, n) = unify(&tys[..2])?;
            let mut a = all(&args[..2], &float_vec(n));
            a.push(cast(args[2].clone(), &FLOAT));
            Some(build(&a, float_vec(n)))
        }
        ("cross", 2) => Some(build(&all(args, &float_vec(3)), float_vec(3))),
        (
            "lessThan" | "lessThanEqual" | "greaterThan" | "greaterThanEqual" | "equal"
            | "notEqual",
            2,
        ) => {
            let (k, n) = unify(&tys)?;
            Some(build(&all(args, &Ty::Num(k, n)), Ty::Num(Kind::Bool, n)))
        }
        ("any" | "all", 1) => match args[0].ty {
            Ty::Num(_, 1) => Some(cast(args[0].clone(), &BOOL)),
            Ty::Num(_, n) => Some(build(&all(args, &Ty::Num(Kind::Bool, n)), BOOL)),
            _ => None,
        },
        ("not", 1) => Some(build(args, args[0].ty.clone())),
        ("isnan" | "isinf", 1) => match args[0].ty {
            Ty::Num(_, n) => Some(build(args, Ty::Num(Kind::Bool, n))),
            _ => None,
        },
        ("transpose", 1) => match args[0].ty {
            Ty::Mat(c, r) => Some(build(args, Ty::Mat(r, c))),
            _ => None,
        },
        ("inverse", 1) => Some(build(args, args[0].ty.clone())),
        ("determinant", 1) => Some(build(args, FLOAT)),
        ("floatBitsToInt" | "floatBitsToUint" | "intBitsToFloat" | "uintBitsToFloat", 1) => {
            let &Ty::Num(_, n) = &args[0].ty else {
                return None;
            };
            let k = match name {
                "floatBitsToInt" => Kind::Int,
                "floatBitsToUint" => Kind::Uint,
                _ => Kind::Float,
            };
            Some(build(args, Ty::Num(k, n)))
        }
        _ => None,
    }
}
