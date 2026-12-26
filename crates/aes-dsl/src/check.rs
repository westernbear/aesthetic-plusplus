//! The type checker (`docs/frontend-spec.md` §4 to §6): imports, names, types and flow
//! narrowing, for the program and for every prelude module it imports.
use crate::builtins::{self, Builtin, MathFn, Method, Receiver};
use crate::native::{self, Kind};
use crate::prelude::{self, Prelude};
use crate::syntax::{ComprehensionKind, Expr, ExprKind, FunctionDef, Module, ParamKind, Span, Stmt, StmtKind};
use crate::ty::{ClassId, ClassInfo, NativeType, ParamInfo, Ty, Types, union};
use crate::{FORBIDDEN_IMPORT, LIMIT_EXCEEDED, MAX_NESTING, SYNTAX_ERROR, TYPE_ERROR};
use aes_ir::schema::Field;
use aes_ir::{Code, Diagnostic};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

/// The most parts a type kept in a name, a return or a call result may have. Without a bound,
/// `x = (x, x)` doubles a type on each line, and a generic `f(f(f(x)))` on each call.
const MAX_TYPE_SIZE: usize = 1000;
/// Bodies checked at once. A call to a function whose body is not checked yet checks it first,
/// so a chain of such calls nests.
const MAX_INFERRING: usize = 64;
/// Findings that get a "did you mean" hint. Finding one compares the name with every candidate,
/// so a program of unknown names would otherwise cost names times candidates.
const MAX_HINTS: usize = 20;

/// A program that passed every static check.
pub struct Checked<'a> {
    pub main: &'a Module,
    pub prelude: &'a Prelude,
}

/// Reports every finding (`DSL001`, `DSL002`, and `DSL007` for `|` and `...` outside an
/// annotation), each with its line, never only the first. A finding in the prelude is a bug in
/// the prelude; its message starts with the module's name and its line is the module's.
pub fn check<'a>(main: &'a Module, prelude: &'a Prelude, source: &'a str) -> Result<Checked<'a>, Vec<Diagnostic>> {
    let mut checker = Checker {
        prelude,
        types: Types::default(),
        modules: HashMap::new(),
        funcs: vec![],
        hinted: 0,
        frames: vec![],
        place: Place { module: "__main__".into(), source, main: true, is_prelude: false },
        findings: vec![],
    };
    checker.module(main);
    if checker.findings.is_empty() {
        return Ok(Checked { main, prelude });
    }
    checker.findings.sort_by_key(|d| d.line);
    Err(checker.findings)
}

struct Checker<'a> {
    prelude: &'a Prelude,
    types: Types,
    /// Each module imported so far and what it exports; `None` while it loads.
    modules: HashMap<String, Option<HashMap<String, Ty>>>,
    funcs: Vec<Func<'a>>,
    /// Findings given a "did you mean" hint so far.
    hinted: usize,
    /// The function bodies being checked, innermost last.
    frames: Vec<Frame>,
    /// The module being checked.
    place: Place<'a>,
    findings: Vec<Diagnostic>,
}

struct Place<'a> {
    module: String,
    source: &'a str,
    /// The top-level program (`__main__`), not an imported prelude or user module.
    main: bool,
    /// A built-in prelude module (may import `typing`).
    is_prelude: bool,
}

struct Func<'a> {
    def: &'a FunctionDef,
    span: Span,
    /// Per parameter: its annotation, `Any` without one; for `*args`, the type of each element.
    params: Vec<Ty>,
    ret: Option<Ty>,
    tparams: Vec<(String, usize)>,
    body: Body,
}

/// A body is checked once: when its module ends, or earlier when a call needs the return type
/// it infers.
enum Body {
    Unchecked,
    Checking,
    /// With the type of its returns.
    Done(Ty),
}

struct Frame {
    declared: Option<Ty>,
    /// The types of the `return`s so far.
    seen: Vec<Ty>,
}

/// The types of names at one point of a scope (§5.6, §6).
#[derive(Clone, Default)]
struct Env {
    names: HashMap<String, Ty>,
    /// Every name the scope binds somewhere: reading one before its binding has run is "used
    /// before assignment", not "unknown".
    bound: Rc<HashSet<String>>,
    /// In a function body: the module's names.
    globals: Option<Rc<HashMap<String, Ty>>>,
    /// Type parameters in scope (`N` of `def f[N: Node]`) and their ids.
    tparams: Rc<Vec<(String, usize)>>,
}

impl Env {
    fn narrowed(&self, facts: Facts) -> Env {
        let mut env = self.clone();
        env.names.extend(facts);
        env
    }
}

/// What a test tells about names: each one's type when the test has that outcome.
type Facts = Vec<(String, Ty)>;

/// A parameter as a call binds it (§5.4).
struct P {
    name: String,
    kind: ParamKind,
    ty: Ty,
    default: bool,
}

fn positional(name: &str, ty: Ty) -> P {
    P { name: name.into(), kind: ParamKind::Normal, ty, default: false }
}

struct Signature {
    name: String,
    params: Vec<P>,
}

impl<'a> Checker<'a> {
    // --- Findings ---

    fn report(&mut self, span: Span, code: &Code, message: String) -> &mut Diagnostic {
        let message = if self.place.main { message } else { format!("{}: {message}", self.place.module) };
        self.findings.push(span.diagnostic(self.place.source, code, message));
        self.findings.last_mut().expect("just pushed")
    }

    fn error(&mut self, span: Span, message: String) -> &mut Diagnostic {
        self.report(span, &TYPE_ERROR, message)
    }

    fn mismatch(&mut self, span: Span, want: &Ty, got: &Ty) {
        let (want, got) = (self.types.show(want), self.types.show(got));
        let d = self.error(span, format!("expected `{want}`, found `{got}`"));
        d.expected = Some(want);
        d.actual = Some(got);
    }

    /// `t`, or `Any` with a finding when it is too large or too deep to keep.
    fn kept(&mut self, span: Span, t: Ty) -> Ty {
        let (size, depth) = t.measure();
        if size <= MAX_TYPE_SIZE && depth <= MAX_NESTING {
            return t;
        }
        let message = format!(
            "this type has {size} parts nested {depth} deep; the limits are {MAX_TYPE_SIZE} parts and {MAX_NESTING} deep"
        );
        self.report(span, &LIMIT_EXCEEDED, message);
        Ty::Any
    }

    /// The candidate closest to `name`, while hints are left.
    fn near<'n>(&mut self, name: &str, candidates: impl IntoIterator<Item = &'n str>) -> Option<String> {
        self.hinted += 1;
        if self.hinted > MAX_HINTS {
            return None;
        }
        closest(name, candidates).map(String::from)
    }

    /// A finding about a name that does not exist, with the nearest one that does as the hint.
    fn unknown(&mut self, span: Span, message: String, near: Option<&str>) {
        let hint = near.map(|n| format!("did you mean `{n}`?"));
        let d = self.error(span, message);
        if hint.is_some() {
            d.hint = hint;
        }
    }

    // --- Modules (§4) ---

    /// Checks a module's statements, then the bodies of its functions; returns its exports: the
    /// names it binds, less those it only imports (`from X import a as a` re-exports `a`).
    fn module(&mut self, m: &'a Module) -> HashMap<String, Ty> {
        let first = self.funcs.len();
        let mut env = Env { bound: Rc::new(bound_names(&m.body)), ..Env::default() };
        self.block(&mut env, &m.body);
        let globals = Rc::new(env.names);
        for id in first..self.funcs.len() {
            if matches!(self.funcs[id].body, Body::Unchecked) {
                self.body(id, globals.clone());
            }
        }
        let private = imported_only(&m.body);
        globals.iter().filter(|(n, _)| !private.contains(n.as_str())).map(|(n, t)| (n.clone(), t.clone())).collect()
    }

    /// Loads a module for an import; false, after reporting, when it may not be imported.
    fn import(&mut self, name: &str, span: Span) -> bool {
        let allowed = name == builtins::MATH_MODULE
            || name == "aesthetic"
            || name.starts_with("aesthetic.")
            || (name == builtins::TYPING && self.place.is_prelude)
            || self.prelude.is_user(name);
        if allowed && self.prelude.is_known(name) {
            if self.prelude.is_user(name) && matches!(self.modules.get(name), Some(None)) {
                self.error(span, format!("circular import of `{name}`"));
                return false;
            }
            self.load(name);
            return true;
        }
        self.report(span, &FORBIDDEN_IMPORT, format!("`{name}` cannot be imported"));
        false
    }

    fn load(&mut self, name: &str) {
        if self.modules.contains_key(name) {
            return;
        }
        self.modules.insert(name.into(), None);
        let exports = match name {
            builtins::IR => {
                let natives =
                    native::natives().iter().map(|n| (n.name.to_string(), Ty::TypeOf(Box::new(self.types.native(n)))));
                let constants =
                    native::constants().into_iter().map(|(n, ty, _)| (n.to_string(), self.types.schema(&ty, false)));
                natives.chain(constants).collect()
            }
            builtins::MATH_MODULE => {
                let functions = builtins::MATH.iter().map(|(n, f)| (n.to_string(), Ty::Math(*f)));
                functions.chain(builtins::MATH_CONSTANTS.iter().map(|(n, _)| (n.to_string(), Ty::Float))).collect()
            }
            builtins::TYPING => HashMap::from([(builtins::SEQUENCE.to_string(), Ty::SequenceForm)]),
            _ => {
                let prelude = self.prelude;
                let module = prelude.module(name).expect("`import` checked that it is a module");
                let source = prelude.source(name).expect("a known module has a source");
                let is_user = prelude.is_user(name);
                let outer = std::mem::replace(
                    &mut self.place,
                    Place { module: name.into(), source, main: false, is_prelude: !is_user },
                );
                let exports = self.module(module);
                self.place = outer;
                exports
            }
        };
        self.modules.insert(name.into(), Some(exports));
    }

    /// `name` of a module: one of its exports, else its submodule.
    fn export(&mut self, module: &str, name: &str) -> Option<Ty> {
        let binding = self.modules.get(module).and_then(Option::as_ref).and_then(|m| m.get(name).cloned());
        prelude::member_in(self.prelude, binding, module, name, |full| {
            self.load(full);
            Ty::Module(full.into())
        })
    }

    fn exports(&self, module: &str) -> Vec<&str> {
        self.modules.get(module).and_then(Option::as_ref).map_or(vec![], |m| m.keys().map(String::as_str).collect())
    }

    // --- Statements ---

    /// Checks statements in order; true when the block cannot run to its end, every path
    /// leaving by `return` or `raise`.
    fn block(&mut self, env: &mut Env, body: &'a [Stmt]) -> bool {
        let mut ends = false;
        for s in body {
            ends |= self.stmt(env, s);
        }
        ends
    }

    fn stmt(&mut self, env: &mut Env, s: &'a Stmt) -> bool {
        match &s.kind {
            StmtKind::Import(aliases) => {
                for a in aliases {
                    let top = a.name.split('.').next().expect("a dotted name has a first part");
                    let ok = self.import(&a.name, s.span) && (a.asname.is_some() || self.import(top, s.span));
                    let (name, module) = match &a.asname {
                        Some(n) => (n.as_str(), a.name.as_str()),
                        None => (top, top),
                    };
                    env.names.insert(name.into(), if ok { Ty::Module(module.into()) } else { Ty::Any });
                }
            }
            StmtKind::ImportFrom { module, names } => {
                let ok = self.import(module, s.span);
                for a in names {
                    let t = match ok.then(|| self.export(module, &a.name)) {
                        Some(Some(t)) => t,
                        Some(None) => {
                            let near = closest(&a.name, self.exports(module)).map(String::from);
                            self.unknown(s.span, format!("`{module}` has no `{}`", a.name), near.as_deref());
                            Ty::Any
                        }
                        None => Ty::Any,
                    };
                    env.names.insert(a.asname.clone().unwrap_or_else(|| a.name.clone()), t);
                }
            }
            StmtKind::Assign { targets, value } => {
                let t = self.expr(env, value, None);
                for target in targets {
                    self.bind(env, target, t.clone());
                }
            }
            StmtKind::AnnAssign { target, annotation, value } => {
                let t = self.annotation(env, annotation);
                if let Some(v) = value {
                    self.expect(env, v, &t);
                    env.names.insert(target.clone(), t);
                }
            }
            StmtKind::Def(def) => self.def(env, def, s.span),
            StmtKind::Class(c) => {
                let base = match c.bases.as_slice() {
                    [] => None,
                    [b] => match self.expr(env, b, None) {
                        Ty::TypeOf(t) if matches!(*t, Ty::Inst(_)) => self.class_of(&t),
                        Ty::Any => None,
                        other => {
                            let other = self.types.show(&other);
                            self.error(b.span, format!("a class's base must be a class, not `{other}`"));
                            None
                        }
                    },
                    [_, b, ..] => {
                        self.error(b.span, "a class has one base at most".into());
                        None
                    }
                };
                let native = base.and_then(|b| self.types.classes[b].native);
                self.types.classes.push(ClassInfo { name: c.name.clone(), native, base });
                env.names.insert(c.name.clone(), Ty::TypeOf(Box::new(Ty::Inst(self.types.classes.len() - 1))));
            }
            StmtKind::Return(value) => {
                let Some(frame) = self.frames.last() else {
                    self.report(s.span, &SYNTAX_ERROR, "`return` belongs in a function".into());
                    return true;
                };
                let t = match (value, frame.declared.clone()) {
                    (Some(v), Some(want)) => self.expect(env, v, &want),
                    (Some(v), None) => self.expr(env, v, None),
                    (None, Some(want)) => {
                        if !self.types.assignable(&Ty::None, &want) {
                            self.mismatch(s.span, &want, &Ty::None);
                        }
                        Ty::None
                    }
                    (None, None) => Ty::None,
                };
                self.frames.last_mut().expect("checked above").seen.push(t);
                return true;
            }
            StmtKind::If { test, body, orelse } => {
                let (_, yes, no) = self.test(env, test);
                let (mut a, mut b) = (env.narrowed(yes), env.narrowed(no));
                let (a_ends, b_ends) = (self.block(&mut a, body), self.block(&mut b, orelse));
                *env = match (a_ends, b_ends) {
                    (true, false) => b,
                    (false, true) => a,
                    _ => self.merge(a, &b),
                };
                return a_ends && b_ends;
            }
            StmtKind::For { target, iter, body } => {
                let items = self.expr(env, iter, None);
                let item = self.element_of(&items, iter.span);
                let mut inner = env.clone();
                self.bind(&mut inner, target, item);
                self.block(&mut inner, body);
                // ponytail: one pass, no fixpoint: a name the body rebinds is joined with its
                // type before the loop, not re-checked with it. Iterate to a fixpoint when a
                // program needs it.
                *env = self.merge(inner, env);
            }
            StmtKind::Raise(e) => {
                let t = self.expr(env, e, None);
                if !matches!(t, Ty::Exception(_) | Ty::Builtin(Builtin::Error(_)) | Ty::Any) {
                    let t = self.types.show(&t);
                    self.error(e.span, format!("only an exception can be raised, not `{t}`"));
                }
                return true;
            }
            StmtKind::Expr(e) => {
                self.expr(env, e, None);
            }
        }
        false
    }

    /// The names bound on both paths, each with the join of its two types.
    fn merge(&self, a: Env, b: &Env) -> Env {
        let names = a
            .names
            .into_iter()
            .filter_map(|(n, t)| b.names.get(&n).map(|u| (n, self.types.join(t, u.clone()))))
            .collect();
        Env { names, ..a }
    }

    fn bind(&mut self, env: &mut Env, target: &Expr, t: Ty) {
        match &target.kind {
            ExprKind::Name(n) => {
                let t = self.kept(target.span, t);
                env.names.insert(n.clone(), t);
            }
            ExprKind::Tuple(targets) => {
                let parts = match t {
                    Ty::Tuple(ts) if ts.len() == targets.len() => ts,
                    Ty::Tuple(ts) => {
                        self.error(
                            target.span,
                            format!("expected {} values to unpack, got {}", targets.len(), ts.len()),
                        );
                        vec![Ty::Any; targets.len()]
                    }
                    t => vec![self.element_of(&t, target.span); targets.len()],
                };
                for (target, t) in targets.iter().zip(parts) {
                    self.bind(env, target, t);
                }
            }
            _ => unreachable!("the parser allows only names and tuples of names as targets"),
        }
    }

    fn def(&mut self, env: &mut Env, def: &'a FunctionDef, span: Span) {
        let mut tparams = vec![];
        for tp in &def.type_params {
            let bound = tp.bound.as_ref().map_or(Ty::Any, |b| self.annotation(env, b));
            tparams.push((tp.name.clone(), self.types.params.len()));
            self.types.params.push(ParamInfo { name: tp.name.clone(), bound });
        }
        let signature = Env { tparams: Rc::new(tparams.clone()), ..env.clone() };
        let mut params = vec![];
        for p in &def.params {
            let t = p.annotation.as_ref().map_or(Ty::Any, |a| self.annotation(&signature, a));
            if let Some(d) = &p.default {
                self.expect(env, d, &t);
            }
            params.push(t);
        }
        let ret = def.returns.as_ref().map(|r| self.annotation(&signature, r));
        self.funcs.push(Func { def, span, params, ret, tparams, body: Body::Unchecked });
        env.names.insert(def.name.clone(), Ty::Func(self.funcs.len() - 1));
    }

    /// Checks a function's body; returns the type of its returns.
    fn body(&mut self, id: usize, globals: Rc<HashMap<String, Ty>>) -> Ty {
        let f = &self.funcs[id];
        let def = f.def;
        let mut names = HashMap::new();
        for (p, t) in def.params.iter().zip(&f.params) {
            let t = if p.kind == ParamKind::VarArgs { Ty::TupleOf(Box::new(t.clone())) } else { t.clone() };
            names.insert(p.name.clone(), t);
        }
        let mut bound = bound_names(&def.body);
        bound.extend(names.keys().cloned());
        let mut env = Env { names, bound: Rc::new(bound), globals: Some(globals), tparams: Rc::new(f.tparams.clone()) };
        let (declared, span) = (f.ret.clone(), f.span);
        self.funcs[id].body = Body::Checking;
        self.frames.push(Frame { declared: declared.clone(), seen: vec![] });
        let ends = self.block(&mut env, &def.body);
        let mut seen = self.frames.pop().expect("pushed above").seen;
        let ret = match declared {
            Some(want) => {
                if !ends && !self.types.assignable(&Ty::None, &want) {
                    let shown = self.types.show(&want);
                    self.error(span, format!("`{}` can reach its end without returning a `{shown}`", def.name));
                }
                want
            }
            None => {
                if !ends {
                    seen.push(Ty::None);
                }
                let joined = self.types.join_all(seen);
                self.kept(span, joined)
            }
        };
        self.funcs[id].body = Body::Done(ret.clone());
        ret
    }

    /// A function's return type: declared, or inferred from its body (§5.4).
    fn returns(&mut self, id: usize, env: &Env) -> Ty {
        let f = &self.funcs[id];
        if let Some(t) = &f.ret {
            return t.clone();
        }
        match &f.body {
            Body::Done(t) => t.clone(),
            // Called before its module ends: the body sees the module's names so far.
            Body::Unchecked if self.frames.len() < MAX_INFERRING => {
                let globals = env.globals.clone().unwrap_or_else(|| Rc::new(env.names.clone()));
                self.body(id, globals)
            }
            // ponytail: a recursive call of a function with no return annotation is `Any`, and so
            // is a call nested past MAX_INFERRING others; their bodies are still checked later.
            Body::Checking | Body::Unchecked => Ty::Any,
        }
    }

    // --- Annotations (§5.1) ---

    fn annotation(&mut self, env: &Env, e: &Expr) -> Ty {
        match &e.kind {
            ExprKind::None => Ty::None,
            ExprKind::Name(n) => match n.as_str() {
                "int" => Ty::Int,
                "float" => Ty::Float,
                "bool" => Ty::Bool,
                "str" => Ty::Str,
                _ => match env.tparams.iter().find(|(p, _)| p == n) {
                    Some((_, id)) => Ty::Param(*id),
                    None => {
                        let t = self.name(env, n, e.span);
                        self.as_type(t, e.span)
                    }
                },
            },
            ExprKind::Attribute { .. } => {
                let t = self.expr(env, e, None);
                self.as_type(t, e.span)
            }
            ExprKind::Binary { op: "|", left, right } => {
                union(vec![self.annotation(env, left), self.annotation(env, right)])
            }
            ExprKind::Subscript { value, index } => {
                let args: Vec<&Expr> = match &index.kind {
                    ExprKind::Tuple(items) => items.iter().collect(),
                    _ => vec![index],
                };
                let form = match &value.kind {
                    ExprKind::Name(n) if ["tuple", "list", "dict", "type"].contains(&n.as_str()) => n.as_str(),
                    _ => match self.expr(env, value, None) {
                        Ty::SequenceForm => builtins::SEQUENCE,
                        Ty::Any => return Ty::Any,
                        _ => "",
                    },
                };
                let one = |me: &mut Self, t: &Expr| Box::new(me.annotation(env, t));
                match (form, args.as_slice()) {
                    ("tuple", [t, Expr { kind: ExprKind::Ellipsis, .. }]) => Ty::TupleOf(one(self, t)),
                    ("tuple", ts) => Ty::Tuple(ts.iter().map(|t| self.annotation(env, t)).collect()),
                    ("list", [t]) => Ty::List(one(self, t)),
                    ("dict", [k, v]) => Ty::Dict(one(self, k), one(self, v)),
                    ("type", [t]) => Ty::TypeOf(one(self, t)),
                    (builtins::SEQUENCE, [t]) => Ty::Seq(one(self, t)),
                    _ => {
                        self.error(
                            e.span,
                            "this is not a type: use `tuple[...]`, `dict[K, V]`, `type[C]` or `Sequence[T]`".into(),
                        );
                        Ty::Any
                    }
                }
            }
            _ => {
                self.error(e.span, "this is not a type".into());
                Ty::Any
            }
        }
    }

    /// What a name that holds a class or a type means in an annotation.
    fn as_type(&mut self, t: Ty, span: Span) -> Ty {
        match t {
            Ty::TypeOf(t) => *t,
            Ty::Any => Ty::Any,
            other => {
                let other = self.types.show(&other);
                self.error(span, format!("{other} is not a type"));
                Ty::Any
            }
        }
    }

    // --- Expressions (§5.3) ---

    /// Checks `e` against `want` (§5.2); returns its type.
    fn expect(&mut self, env: &Env, e: &Expr, want: &Ty) -> Ty {
        let got = self.expr(env, e, Some(want));
        if !self.types.assignable(&got, want) {
            self.mismatch(e.span, want, &got);
        }
        got
    }

    /// The type of `e`; a display or `x or {}` reads `expected` (§5.3). An expression already
    /// reported has the type `Any`, so one mistake is one finding.
    fn expr(&mut self, env: &Env, e: &Expr, expected: Option<&Ty>) -> Ty {
        match &e.kind {
            ExprKind::None => Ty::None,
            ExprKind::Bool(_) => Ty::Bool,
            ExprKind::Int(_) => Ty::Int,
            ExprKind::Float(_) => Ty::Float,
            ExprKind::Str(s) => Ty::Lit(s.as_str().into()),
            ExprKind::Ellipsis => {
                self.report(e.span, &SYNTAX_ERROR, "`...` belongs only in a `tuple[T, ...]` annotation".into());
                Ty::Any
            }
            ExprKind::Name(n) => self.name(env, n, e.span),
            ExprKind::Attribute { value, attr } => {
                let t = self.expr(env, value, None);
                self.member(&t, attr, e.span)
            }
            ExprKind::Call { func, args, keywords } => self.call(env, e, func, args, keywords),
            ExprKind::Tuple(items) => self.tuple(env, items, expected),
            ExprKind::List(items) => self.list(env, e.span, items, expected),
            ExprKind::Dict(pairs) => self.dict(env, e.span, pairs, expected),
            ExprKind::Unary { op, operand } => {
                let t = self.expr(env, operand, None);
                match (*op, &t) {
                    ("not", _) => Ty::Bool,
                    (_, Ty::Int | Ty::Float | Ty::Any) => t,
                    (_, Ty::Native(NativeType(n))) if matches!(n.kind, Kind::Unit) => t,
                    _ => {
                        let t = self.types.show(&t);
                        self.error(e.span, format!("unary `{op}` does not apply to `{t}`"));
                        Ty::Any
                    }
                }
            }
            ExprKind::Binary { op: "|", .. } => {
                self.report(e.span, &SYNTAX_ERROR, "`|` joins types in an annotation only; for values use `or`".into());
                Ty::Any
            }
            ExprKind::Binary { op, left, right } => {
                let (a, b) = (self.expr(env, left, None), self.expr(env, right, None));
                match self.arith(op, &a, &b, right) {
                    Some(t) => t,
                    None => {
                        let (a, b) = (self.types.show(&a), self.types.show(&b));
                        self.error(e.span, format!("`{op}` does not apply to `{a}` and `{b}`"));
                        Ty::Any
                    }
                }
            }
            ExprKind::BoolOp { and, left, right } => {
                let (a, yes, no) = self.test(env, left);
                let (side, first) =
                    if *and { (env.narrowed(yes), self.falsy(&a)) } else { (env.narrowed(no), not_none(&a)) };
                let fallback = if *and { None } else { Some(&first) };
                let b = self.expr(&side, right, expected.or(fallback));
                self.types.join(first, b)
            }
            ExprKind::Compare { left, rest } => {
                let mut a = self.expr(env, left, None);
                for (op, right) in rest {
                    let b = self.expr(env, right, None);
                    let applies = match *op {
                        "in" | "not in" => self.holds(&b, &a),
                        "<" | "<=" | ">" | ">=" => self.ordered(&a, &b),
                        _ => true,
                    };
                    if !applies {
                        let (x, y) = (self.types.show(&a), self.types.show(&b));
                        self.error(right.span, format!("`{op}` does not apply to `{x}` and `{y}`"));
                    }
                    a = b;
                }
                Ty::Bool
            }
            ExprKind::IfExp { test, body, orelse } => {
                let (_, yes, no) = self.test(env, test);
                let a = self.expr(&env.narrowed(yes), body, expected);
                let b = self.expr(&env.narrowed(no), orelse, expected);
                self.types.join(a, b)
            }
            ExprKind::Subscript { value, index } => {
                let t = self.expr(env, value, None);
                self.subscript(env, &t, index)
            }
            ExprKind::Slice { .. } | ExprKind::Starred(_) => {
                self.error(e.span, "this belongs inside `[]`, a display or a call".into());
                Ty::Any
            }
            ExprKind::Comprehension { kind, element, value, clauses } => {
                let mut inner = env.clone();
                for c in clauses {
                    let items = self.expr(&inner, &c.iter, None);
                    let item = self.element_of(&items, c.iter.span);
                    self.bind(&mut inner, &c.target, item);
                    for cond in &c.conditions {
                        let (_, yes, _) = self.test(&inner, cond);
                        inner = inner.narrowed(yes);
                    }
                }
                let t = self.expr(&inner, element, None);
                match (kind, value) {
                    (ComprehensionKind::Dict, Some(v)) => {
                        Ty::Dict(Box::new(widen(t)), Box::new(widen(self.expr(&inner, v, None))))
                    }
                    (ComprehensionKind::Generator, _) => Ty::Gen(Box::new(t)),
                    _ => Ty::List(Box::new(widen(t))),
                }
            }
        }
    }

    fn name(&mut self, env: &Env, n: &str, span: Span) -> Ty {
        if let Some(t) = env.names.get(n) {
            return t.clone();
        }
        if env.bound.contains(n) {
            self.error(span, format!("`{n}` is used before assignment"));
            return Ty::Any;
        }
        if let Some(t) = env.globals.as_ref().and_then(|g| g.get(n)) {
            return t.clone();
        }
        if let Some(b) = builtins::builtin(n) {
            return Ty::Builtin(b);
        }
        let known = env.names.keys().chain(env.globals.iter().flat_map(|g| g.keys())).map(String::as_str);
        let near = self.near(n, known.chain(builtins::BUILTINS.iter().map(|(b, _)| *b)));
        self.unknown(span, format!("unknown name `{n}`"), near.as_deref());
        Ty::Any
    }

    /// A tuple display: per position when a fixed tuple of its length is expected, else each
    /// item against the element type a `tuple[T, ...]` or `Sequence[T]` wants.
    fn tuple(&mut self, env: &Env, items: &[Expr], expected: Option<&Ty>) -> Ty {
        let starred = items.iter().any(|i| matches!(i.kind, ExprKind::Starred(_)));
        let want = self.wanted(expected, |m| match m {
            Ty::Tuple(ts) => !starred && ts.len() == items.len(),
            Ty::TupleOf(_) | Ty::Seq(_) => true,
            _ => false,
        });
        match &want {
            Some(Ty::Tuple(ts)) => {
                for (e, t) in items.iter().zip(ts) {
                    self.expect(env, e, t);
                }
            }
            Some(Ty::TupleOf(t) | Ty::Seq(t)) => {
                self.elements(env, items, Some(t));
            }
            _ => {
                let ts = self.elements(env, items, None);
                return if starred { Ty::TupleOf(Box::new(self.types.join_all(ts))) } else { Ty::Tuple(ts) };
            }
        }
        want.expect("matched above")
    }

    fn list(&mut self, env: &Env, span: Span, items: &[Expr], expected: Option<&Ty>) -> Ty {
        match self.wanted(expected, |m| matches!(m, Ty::List(_) | Ty::Seq(_))) {
            Some(want) => {
                let (Ty::List(t) | Ty::Seq(t)) = &want else { unreachable!("`wanted` found a list or a sequence") };
                self.elements(env, items, Some(t));
                want
            }
            None if items.is_empty() => {
                self.error(
                    span,
                    "an empty `[]` needs a type: give it where a sequence is expected, or use `()`".into(),
                );
                Ty::Any
            }
            None => {
                let ts = self.elements(env, items, None);
                Ty::List(Box::new(widen(self.types.join_all(ts))))
            }
        }
    }

    fn dict(&mut self, env: &Env, span: Span, pairs: &[(Expr, Expr)], expected: Option<&Ty>) -> Ty {
        match self.wanted(expected, |m| matches!(m, Ty::Dict(..))) {
            Some(Ty::Dict(k, v)) => {
                for (a, b) in pairs {
                    self.expect(env, a, &k);
                    self.expect(env, b, &v);
                }
                Ty::Dict(k, v)
            }
            _ if pairs.is_empty() => {
                self.error(span, "an empty `{}` needs a type: give it where a dict is expected".into());
                Ty::Any
            }
            _ => {
                let ks: Vec<Ty> = pairs.iter().map(|(k, _)| self.expr(env, k, None)).collect();
                let vs: Vec<Ty> = pairs.iter().map(|(_, v)| self.expr(env, v, None)).collect();
                Ty::Dict(Box::new(widen(self.types.join_all(ks))), Box::new(widen(self.types.join_all(vs))))
            }
        }
    }

    /// The member of the expected type that a display of this shape is read as.
    fn wanted(&self, expected: Option<&Ty>, fits: impl Fn(&Ty) -> bool) -> Option<Ty> {
        expected.and_then(|t| self.types.members(t).into_iter().find(|m| fits(m)))
    }

    /// The types of a display's items, `*e` giving the type of `e`'s elements; each checked
    /// against `want` when there is one.
    fn elements(&mut self, env: &Env, items: &[Expr], want: Option<&Ty>) -> Vec<Ty> {
        let mut out = vec![];
        for e in items {
            out.push(match (&e.kind, want) {
                (ExprKind::Starred(inner), _) => {
                    let t = self.expr(env, inner, None);
                    let item = self.element_of(&t, inner.span);
                    if let Some(want) = want.filter(|w| !self.types.assignable(&item, w)) {
                        self.mismatch(inner.span, want, &item);
                    }
                    item
                }
                (_, Some(want)) => self.expect(env, e, want),
                (_, None) => self.expr(env, e, None),
            });
        }
        out
    }

    /// The type of `a op b` (§7); `None` when the operator does not apply.
    fn arith(&self, op: &str, a: &Ty, b: &Ty, right: &Expr) -> Option<Ty> {
        use Ty::{Any, Float, Int, List, Lit, Native, Str, Tuple, TupleOf};
        let unit = |t: &Ty| matches!(t, Native(NativeType(n)) if matches!(n.kind, Kind::Unit));
        let num = |t: &Ty| matches!(t, Int | Float);
        let text = |t: &Ty| matches!(t, Str | Lit(_));
        Some(match (op, a, b) {
            (_, Any, _) | (_, _, Any) => Any,
            ("+" | "-" | "*", Int, Int) => Int,
            // A literal is never negative (`-1` is unary minus), so the result stays an int.
            ("**", Int, Int) if matches!(right.kind, ExprKind::Int(_)) => Int,
            _ if num(a) && num(b) => Float,
            ("+" | "-", _, _) if unit(a) && a == b => a.clone(),
            ("*" | "/", _, _) if unit(a) && num(b) => a.clone(),
            ("*", _, _) if num(a) && unit(b) => b.clone(),
            ("+", _, _) if text(a) && text(b) => Str,
            ("+", Tuple(x), Tuple(y)) => Tuple(x.iter().chain(y).cloned().collect()),
            ("+", Tuple(_) | TupleOf(_), Tuple(_) | TupleOf(_)) => {
                TupleOf(Box::new(self.types.join(self.element(a)?, self.element(b)?)))
            }
            ("+", List(x), List(y)) => List(Box::new(self.types.join((**x).clone(), (**y).clone()))),
            _ => return None,
        })
    }

    /// `item in container` applies.
    fn holds(&self, container: &Ty, item: &Ty) -> bool {
        self.types.members(container).iter().all(|c| match c {
            Ty::Str | Ty::Lit(_) => self.types.assignable(item, &Ty::Str),
            Ty::Any | Ty::Tuple(_) | Ty::TupleOf(_) | Ty::List(_) | Ty::Seq(_) | Ty::Dict(..) => true,
            _ => false,
        })
    }

    /// `a < b` applies: numbers, strings, one unit, tuples, lists.
    fn ordered(&self, a: &Ty, b: &Ty) -> bool {
        use Ty::{Any, Float, Int, List, Lit, Native, Seq, Str, Tuple, TupleOf};
        match (a, b) {
            (Any, _) | (_, Any) => true,
            (Int | Float, Int | Float) | (Str | Lit(_), Str | Lit(_)) => true,
            (Native(NativeType(n)), Native(_)) => a == b && matches!(n.kind, Kind::Unit),
            (Tuple(_) | TupleOf(_) | Seq(_), Tuple(_) | TupleOf(_) | Seq(_)) | (List(_) | Seq(_), List(_) | Seq(_)) => {
                true
            }
            _ => false,
        }
    }

    fn subscript(&mut self, env: &Env, t: &Ty, index: &Expr) -> Ty {
        if let ExprKind::Slice { lower, upper } = &index.kind {
            for bound in [lower, upper].into_iter().flatten() {
                self.expect(env, bound, &Ty::Int);
            }
            let sliced = match t {
                Ty::Lit(_) => Some(Ty::Str),
                Ty::Any | Ty::Str | Ty::List(_) | Ty::Seq(_) | Ty::TupleOf(_) => Some(t.clone()),
                Ty::Tuple(_) => self.element(t).map(|e| Ty::TupleOf(Box::new(e))),
                _ => None,
            };
            return sliced.unwrap_or_else(|| {
                let t = self.types.show(t);
                self.error(index.span, format!("`{t}` cannot be sliced"));
                Ty::Any
            });
        }
        if let Ty::Dict(k, v) = t {
            self.expect(env, index, k);
            return (**v).clone();
        }
        self.expect(env, index, &Ty::Int);
        match t {
            Ty::Any => Ty::Any,
            Ty::Tuple(ts) => match literal_index(index) {
                Some(i) => {
                    let at = if i < 0 { i + ts.len() as i64 } else { i };
                    match usize::try_from(at).ok().and_then(|at| ts.get(at)) {
                        Some(t) => t.clone(),
                        None => {
                            let t = self.types.show(t);
                            self.error(index.span, format!("index {i} is out of range for `{t}`"));
                            Ty::Any
                        }
                    }
                }
                None => self.types.join_all(ts.clone()),
            },
            Ty::TupleOf(e) | Ty::List(e) | Ty::Seq(e) => (**e).clone(),
            Ty::Str | Ty::Lit(_) => Ty::Str,
            _ => {
                let t = self.types.show(t);
                self.error(index.span, format!("`{t}` cannot be indexed"));
                Ty::Any
            }
        }
    }

    /// The type of each item when iterating over `t`; `None` when it cannot be.
    fn element(&self, t: &Ty) -> Option<Ty> {
        Some(match t {
            Ty::Any => Ty::Any,
            Ty::Tuple(ts) => self.types.join_all(ts.clone()),
            Ty::TupleOf(t) | Ty::List(t) | Ty::Seq(t) | Ty::Gen(t) => (**t).clone(),
            Ty::Dict(k, _) => (**k).clone(),
            Ty::Str | Ty::Lit(_) => Ty::Str,
            Ty::Param(p) => return self.element(&self.types.params[*p].bound),
            Ty::Union(ts) => {
                let mut out = Ty::Never;
                for t in ts {
                    out = self.types.join(out, self.element(t)?);
                }
                out
            }
            _ => return None,
        })
    }

    fn element_of(&mut self, t: &Ty, span: Span) -> Ty {
        match self.element(t) {
            Some(item) => item,
            None => {
                let t = self.types.show(t);
                self.error(span, format!("`{t}` cannot be iterated over"));
                Ty::Any
            }
        }
    }

    // --- Members (§5.7) ---

    fn member(&mut self, t: &Ty, name: &str, span: Span) -> Ty {
        if let Some(found) = self.attribute(t, name) {
            return found;
        }
        let candidates: Vec<String> = match t {
            Ty::Module(m) => self.exports(m).into_iter().map(String::from).collect(),
            _ => self.class_of(t).map_or(vec![], |c| self.types.fields(c).iter().map(|f| f.name.to_string()).collect()),
        };
        let near = self.near(name, candidates.iter().map(String::as_str));
        let shown = self.types.show(t);
        self.unknown(span, format!("`{shown}` has no attribute `{name}`"), near.as_deref());
        Ty::Any
    }

    fn attribute(&mut self, t: &Ty, name: &str) -> Option<Ty> {
        let receiver = match t {
            Ty::Any => return Some(Ty::Any),
            Ty::Module(m) => return self.export(m, name),
            Ty::Inst(_) | Ty::Param(_) => {
                let c = self.class_of(t)?;
                if let Some(f) = self.types.fields(c).iter().find(|f| f.name == name) {
                    return Some(self.types.schema(&f.ty, false));
                }
                Receiver::Instance
            }
            Ty::Str | Ty::Lit(_) => Receiver::Str,
            Ty::Dict(..) => Receiver::Dict,
            Ty::Union(_) | Ty::Native(_) => {
                let members = self.types.members(t);
                if members.len() == 1 && &members[0] == t {
                    return None;
                }
                let mut out = Ty::Never;
                for m in members {
                    let found = self.attribute(&m, name)?;
                    out = self.types.join(out, found);
                }
                return Some(out);
            }
            _ => return None,
        };
        builtins::method(receiver, name).map(|m| Ty::Method(m, Box::new(t.clone())))
    }

    /// The class whose fields `t` has: an instance's, or a type parameter's bound's.
    fn class_of(&self, t: &Ty) -> Option<ClassId> {
        match t {
            Ty::Inst(c) => Some(*c),
            Ty::Param(p) => self.class_of(&self.types.params[*p].bound),
            _ => None,
        }
    }

    // --- Calls (§5.4, §5.5) ---

    fn call(&mut self, env: &Env, call: &Expr, func: &Expr, args: &[Expr], keywords: &[(String, Expr)]) -> Ty {
        let f = self.expr(env, func, None);
        let Some(signature) = self.signature(&f) else {
            if f != Ty::Any {
                let shown = self.types.show(&f);
                self.error(func.span, format!("`{shown}` cannot be called"));
            }
            let args = args.iter().map(|a| if let ExprKind::Starred(inner) = &a.kind { &**inner } else { a });
            for a in args.chain(keywords.iter().map(|(_, v)| v)) {
                self.expr(env, a, None);
            }
            return Ty::Any;
        };
        let (binds, types) = self.arguments(env, call, &signature, args, keywords);
        match f {
            Ty::Func(id) => {
                let ret = subst(&self.returns(id, env), &binds);
                self.kept(call.span, ret)
            }
            Ty::TypeOf(t) => *t,
            Ty::Builtin(b) => {
                let arg = |i: usize| types[i].first().cloned().unwrap_or(Ty::Any);
                match b {
                    Builtin::Float => Ty::Float,
                    Builtin::Int | Builtin::Len => Ty::Int,
                    Builtin::All => Ty::Bool,
                    Builtin::Tuple => match arg(0) {
                        Ty::Tuple(ts) => Ty::Tuple(ts),
                        t => Ty::TupleOf(Box::new(self.element(&t).unwrap_or(Ty::Any))),
                    },
                    Builtin::Sorted => Ty::List(Box::new(self.element(&arg(0)).unwrap_or(Ty::Any))),
                    Builtin::Range => Ty::Seq(Box::new(Ty::Int)),
                    Builtin::Min | Builtin::Max => match args {
                        [one] if !matches!(one.kind, ExprKind::Starred(_)) => self.element_of(&arg(0), one.span),
                        _ => self.types.join_all(types[0].clone()),
                    },
                    Builtin::Abs => {
                        if arg(0) == Ty::Int {
                            Ty::Int
                        } else {
                            Ty::Float
                        }
                    }
                    Builtin::Round => {
                        if arg(0) == Ty::Int || types[1].is_empty() {
                            Ty::Int
                        } else {
                            Ty::Float
                        }
                    }
                    Builtin::IsInstance => {
                        let classes = arg(1);
                        if classes != Ty::Any && self.classes(&classes).is_none() {
                            let shown = self.types.show(&classes);
                            self.error(
                                call.span,
                                format!("isinstance() takes a class or a tuple of classes, not `{shown}`"),
                            );
                        }
                        Ty::Bool
                    }
                    Builtin::Error(e) => Ty::Exception(e),
                }
            }
            Ty::Math(MathFn::Floor | MathFn::Ceil) => Ty::Int,
            Ty::Math(MathFn::IsFinite) => Ty::Bool,
            Ty::Math(_) => Ty::Float,
            Ty::Method(Method::StartsWith, _) => Ty::Bool,
            Ty::Method(Method::Items, receiver) => match *receiver {
                Ty::Dict(k, v) => Ty::List(Box::new(Ty::Tuple(vec![*k, *v]))),
                _ => Ty::Any,
            },
            Ty::Method(Method::Replace, receiver) => *receiver,
            _ => unreachable!("only what has a signature is called"),
        }
    }

    /// The parameters of what `f` calls; `None` when it cannot be called.
    fn signature(&self, f: &Ty) -> Option<Signature> {
        let (name, params) = match f {
            Ty::Func(id) => {
                let f = &self.funcs[*id];
                let params = f.def.params.iter().zip(&f.params);
                (
                    f.def.name.clone(),
                    params
                        .map(|(p, t)| P {
                            name: p.name.clone(),
                            kind: p.kind,
                            ty: t.clone(),
                            default: p.default.is_some(),
                        })
                        .collect(),
                )
            }
            Ty::TypeOf(t) => match (&**t, self.class_of(t)) {
                (_, Some(c)) => (self.types.classes[c].name.clone(), self.fields(c, false)),
                (Ty::Native(NativeType(n)), None) => match &n.kind {
                    Kind::Unit => (n.name.into(), vec![positional("value", Ty::Float)]),
                    Kind::Wrapper(inner) => (n.name.into(), vec![positional("value", self.types.schema(inner, true))]),
                    _ => return None,
                },
                _ => return None,
            },
            Ty::Builtin(b) => {
                let name = builtins::BUILTINS.iter().find(|(_, x)| x == b).expect("every builtin has a name").0;
                (name.into(), builtin_params(*b))
            }
            Ty::Math(m) => {
                let name = builtins::MATH.iter().find(|(_, x)| x == m).expect("every math function has a name").0;
                (format!("math.{name}"), vec![positional("x", Ty::Float)])
            }
            Ty::Method(Method::StartsWith, _) => ("startswith".into(), vec![positional("prefix", Ty::Str)]),
            Ty::Method(Method::Items, _) => ("items".into(), vec![]),
            Ty::Method(Method::Replace, receiver) => ("replace".into(), self.fields(self.class_of(receiver)?, true)),
            _ => return None,
        };
        Some(Signature { name, params })
    }

    /// A class's fields as keyword parameters: of its constructor, or of `replace`, which may
    /// leave any of them out (§5.7).
    fn fields(&self, c: ClassId, replace: bool) -> Vec<P> {
        let field = |f: &Field| P {
            name: f.name.into(),
            kind: ParamKind::KeywordOnly,
            ty: self.types.schema(&f.ty, true),
            default: replace || native::omitted(&f.ty).is_some(),
        };
        self.types.fields(c).iter().map(field).collect()
    }

    /// Binds a call's arguments to the parameters and checks each against its parameter's
    /// type (§5.4), inferring the type parameters (§5.5). Returns what each type parameter is
    /// bound to, and the types of each parameter's arguments.
    fn arguments(
        &mut self,
        env: &Env,
        call: &Expr,
        sig: &Signature,
        args: &[Expr],
        keywords: &[(String, Expr)],
    ) -> (BTreeMap<usize, Ty>, Vec<Vec<Ty>>) {
        let params = &sig.params;
        let mut given: Vec<Vec<(&Expr, bool)>> = vec![vec![]; params.len()];
        let normal: Vec<usize> = (0..params.len()).filter(|&i| params[i].kind == ParamKind::Normal).collect();
        let varargs = params.iter().position(|p| p.kind == ParamKind::VarArgs);
        let mut slots = normal.iter().copied();
        for a in args {
            // ponytail: `*e` always goes to `*args`, never to the plain parameters still empty;
            // a fixed tuple could fill those when a program needs it (§5.4).
            let (e, starred, slot) = match &a.kind {
                ExprKind::Starred(inner) => (&**inner, true, varargs),
                _ => (a, false, slots.next().or(varargs)),
            };
            match slot {
                Some(i) => given[i].push((e, starred)),
                None => {
                    let message = match (starred, normal.len()) {
                        (true, _) => format!("`{}` has no `*args` for a `*` argument", sig.name),
                        (false, 1) => format!("`{}` takes 1 positional argument", sig.name),
                        (false, n) => format!("`{}` takes {n} positional arguments", sig.name),
                    };
                    self.error(a.span, message);
                    self.expr(env, e, None);
                }
            }
        }
        for (k, v) in keywords {
            match params.iter().position(|p| p.name == *k && p.kind != ParamKind::VarArgs) {
                Some(i) if !given[i].is_empty() => {
                    self.error(v.span, format!("`{}` got `{k}` twice", sig.name));
                    self.expr(env, v, None);
                }
                Some(i) => given[i].push((v, false)),
                None => {
                    let names = params.iter().filter(|p| p.kind != ParamKind::VarArgs).map(|p| p.name.as_str());
                    let near = self.near(k, names);
                    self.unknown(v.span, format!("`{}` has no parameter `{k}`", sig.name), near.as_deref());
                    self.expr(env, v, None);
                }
            }
        }
        for (p, g) in params.iter().zip(&given) {
            if g.is_empty() && !p.default && p.kind != ParamKind::VarArgs {
                self.error(call.span, format!("`{}` is missing `{}`", sig.name, p.name));
            }
        }
        let mut binds: BTreeMap<usize, (Ty, Span)> = BTreeMap::new();
        let mut generic_args = vec![];
        let mut types = vec![];
        for (p, g) in params.iter().zip(given) {
            let generic = mentions_param(&p.ty);
            let mut ts = vec![];
            for (e, starred) in g {
                let t = match (starred, generic) {
                    (false, false) => self.expect(env, e, &p.ty),
                    (false, true) => self.expr(env, e, None),
                    (true, _) => {
                        let t = self.expr(env, e, None);
                        let item = self.element_of(&t, e.span);
                        if !generic && !self.types.assignable(&item, &p.ty) {
                            self.mismatch(e.span, &p.ty, &item);
                        }
                        item
                    }
                };
                if generic {
                    infer(&self.types, &p.ty, &t, e.span, &mut binds);
                    generic_args.push((e.span, &p.ty, t.clone()));
                }
                ts.push(t);
            }
            types.push(ts);
        }
        for (&id, (t, span)) in &binds {
            let bound = &self.types.params[id].bound;
            if !self.types.assignable(t, bound) {
                let (shown, want) = (self.types.show(t), self.types.show(bound));
                let message = format!("`{shown}` does not satisfy `{}: {want}`", self.types.params[id].name);
                let d = self.error(*span, message);
                d.expected = Some(want);
                d.actual = Some(shown);
            }
        }
        let binds: BTreeMap<usize, Ty> = binds.into_iter().map(|(id, (t, _))| (id, t)).collect();
        for (span, want, got) in generic_args {
            let want = subst(want, &binds);
            if !self.types.assignable(&got, &want) {
                self.mismatch(span, &want, &got);
            }
        }
        (binds, types)
    }

    /// The classes an `isinstance` names: one class or a tuple of them.
    fn classes(&self, t: &Ty) -> Option<Vec<ClassId>> {
        match t {
            Ty::TypeOf(t) if matches!(**t, Ty::Inst(_)) => Some(vec![self.class_of(t)?]),
            Ty::Tuple(ts) => ts.iter().map(|t| self.classes(t).and_then(|c| c.first().copied())).collect(),
            _ => None,
        }
    }

    // --- Narrowing (§5.6) ---

    /// A condition's type, and what it tells about names when true and when false.
    fn test(&mut self, env: &Env, e: &Expr) -> (Ty, Facts, Facts) {
        match &e.kind {
            ExprKind::Unary { op: "not", operand } => {
                let (_, yes, no) = self.test(env, operand);
                (Ty::Bool, no, yes)
            }
            ExprKind::Name(n) => {
                let t = self.expr(env, e, None);
                let (yes, no) = (not_none(&t), self.falsy(&t));
                (t, vec![(n.clone(), yes)], vec![(n.clone(), no)])
            }
            ExprKind::Compare { left, rest } => match (&left.kind, rest.as_slice()) {
                (ExprKind::Name(n), [(op @ ("is" | "is not"), Expr { kind: ExprKind::None, .. })]) => {
                    let t = self.expr(env, left, None);
                    let (none, some) = (vec![(n.clone(), Ty::None)], vec![(n.clone(), not_none(&t))]);
                    if *op == "is" { (Ty::Bool, none, some) } else { (Ty::Bool, some, none) }
                }
                _ => (self.expr(env, e, None), vec![], vec![]),
            },
            ExprKind::Call { func, args, keywords } if keywords.is_empty() => {
                let before = self.findings.len();
                let t = self.expr(env, e, None);
                let [x @ Expr { kind: ExprKind::Name(n), .. }, classes] = args.as_slice() else {
                    return (t, vec![], vec![]);
                };
                if self.findings.len() > before || self.expr(env, func, None) != Ty::Builtin(Builtin::IsInstance) {
                    return (t, vec![], vec![]);
                }
                let x = self.expr(env, x, None);
                let classes = self.expr(env, classes, None);
                let (yes, no) = self.isinstance(&x, &self.classes(&classes).unwrap_or_default());
                (t, vec![(n.clone(), yes)], vec![(n.clone(), no)])
            }
            _ => (self.expr(env, e, None), vec![], vec![]),
        }
    }

    /// `x: t` narrowed by `isinstance(x, classes)`: the members that are one of them, a base
    /// narrowed to the subclass; and the members that are not.
    fn isinstance(&self, t: &Ty, classes: &[ClassId]) -> (Ty, Ty) {
        let (mut yes, mut no) = (vec![], vec![]);
        for m in self.types.members(t) {
            match m {
                Ty::Inst(c) if classes.iter().any(|&k| self.types.is_subclass(c, k)) => yes.push(m),
                Ty::Inst(c) => {
                    yes.extend(classes.iter().filter(|&&k| self.types.is_subclass(k, c)).map(|&k| Ty::Inst(k)));
                    no.push(m);
                }
                Ty::Any => {
                    yes.extend(classes.iter().map(|&k| Ty::Inst(k)));
                    no.push(m);
                }
                m => no.push(m),
            }
        }
        (union(yes), union(no))
    }

    /// What `t` may be when it tests false: never a class instance or a unit.
    fn falsy(&self, t: &Ty) -> Ty {
        let members = match t {
            Ty::Union(ts) => ts.clone(),
            t => vec![t.clone()],
        };
        let can_be_false = |m: &Ty| match m {
            Ty::Native(NativeType(n)) => matches!(n.kind, Kind::Literal(_)),
            _ => matches!(
                m,
                Ty::Any
                    | Ty::None
                    | Ty::Bool
                    | Ty::Int
                    | Ty::Float
                    | Ty::Str
                    | Ty::Lit(_)
                    | Ty::Tuple(_)
                    | Ty::TupleOf(_)
                    | Ty::List(_)
                    | Ty::Seq(_)
                    | Ty::Dict(..)
            ),
        };
        union(members.into_iter().filter(can_be_false).collect())
    }
}

/// The element type a list or dict built without an expected type gets: a string literal is a
/// `str` there, as `parts = {"cap": m}` must be a `dict[str, Material]` (dicts are invariant).
fn widen(t: Ty) -> Ty {
    match t {
        Ty::Lit(_) => Ty::Str,
        Ty::Union(ts) => union(ts.into_iter().map(widen).collect()),
        t => t,
    }
}

fn not_none(t: &Ty) -> Ty {
    match t {
        Ty::Union(ts) => union(ts.iter().filter(|t| **t != Ty::None).cloned().collect()),
        Ty::None => Ty::Never,
        t => t.clone(),
    }
}

fn builtin_params(b: Builtin) -> Vec<P> {
    let any = || Box::new(Ty::Any);
    let sized = vec![Ty::Str, Ty::Seq(any()), Ty::Dict(any(), any())];
    match b {
        Builtin::Float => vec![positional("x", union(vec![Ty::Float, Ty::Str]))],
        Builtin::Int => {
            vec![
                positional("x", union(vec![Ty::Float, Ty::Str, Ty::Bool])),
                P { default: true, ..positional("base", Ty::Int) },
            ]
        }
        Builtin::Len => vec![positional("x", union(sized))],
        Builtin::All | Builtin::Tuple | Builtin::Sorted => {
            vec![positional("x", union([sized, vec![Ty::Gen(any())]].concat()))]
        }
        Builtin::Range => {
            let bound = |name| P { default: true, ..positional(name, Ty::Int) };
            vec![positional("start", Ty::Int), bound("stop"), bound("step")]
        }
        Builtin::Min | Builtin::Max => vec![P { kind: ParamKind::VarArgs, ..positional("values", Ty::Any) }],
        Builtin::Abs => vec![positional("x", Ty::Float)],
        Builtin::Round => vec![positional("x", Ty::Float), P { default: true, ..positional("ndigits", Ty::Int) }],
        Builtin::IsInstance => vec![positional("x", Ty::Any), positional("classes", Ty::Any)],
        Builtin::Error(_) => vec![P { default: true, ..positional("message", Ty::Str) }],
    }
}

fn mentions_param(t: &Ty) -> bool {
    match t {
        Ty::Param(_) => true,
        Ty::Tuple(ts) | Ty::Union(ts) => ts.iter().any(mentions_param),
        Ty::TupleOf(t) | Ty::Seq(t) | Ty::List(t) | Ty::Gen(t) | Ty::TypeOf(t) | Ty::Method(_, t) => mentions_param(t),
        Ty::Dict(k, v) => mentions_param(k) || mentions_param(v),
        _ => false,
    }
}

/// `t` with each type parameter replaced by what it is bound to; one never bound is `Any`.
fn subst(t: &Ty, binds: &BTreeMap<usize, Ty>) -> Ty {
    let each = |t: &Ty| Box::new(subst(t, binds));
    match t {
        Ty::Param(p) => binds.get(p).cloned().unwrap_or(Ty::Any),
        Ty::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| subst(t, binds)).collect()),
        Ty::Union(ts) => union(ts.iter().map(|t| subst(t, binds)).collect()),
        Ty::TupleOf(t) => Ty::TupleOf(each(t)),
        Ty::Seq(t) => Ty::Seq(each(t)),
        Ty::List(t) => Ty::List(each(t)),
        Ty::Gen(t) => Ty::Gen(each(t)),
        Ty::TypeOf(t) => Ty::TypeOf(each(t)),
        Ty::Method(m, t) => Ty::Method(*m, each(t)),
        Ty::Dict(k, v) => Ty::Dict(each(k), each(v)),
        t => t.clone(),
    }
}

/// Binds the type parameters in a parameter's type `p` from an argument's type `t` (§5.5):
/// `N` takes the join of its arguments, `type[N]` the class passed.
// ponytail: only `N` and `type[N]` infer; in `tuple[N, N]` or `N | None`, `N` stays unbound and
// so `Any`. Recurse into those when a prelude signature needs it.
fn infer(types: &Types, p: &Ty, t: &Ty, span: Span, binds: &mut BTreeMap<usize, (Ty, Span)>) {
    match (p, t) {
        (Ty::Param(id), _) => {
            let (bound, _) = binds.entry(*id).or_insert((Ty::Never, span));
            *bound = types.join(std::mem::replace(bound, Ty::Never), t.clone());
        }
        (Ty::TypeOf(p), Ty::TypeOf(t)) => infer(types, p, t, span, binds),
        _ => {}
    }
}

/// Every name a block binds anywhere, nested blocks included (comprehensions are not).
fn bound_names(body: &[Stmt]) -> HashSet<String> {
    fn targets(e: &Expr, out: &mut HashSet<String>) {
        match &e.kind {
            ExprKind::Name(n) => {
                out.insert(n.clone());
            }
            ExprKind::Tuple(items) => items.iter().for_each(|t| targets(t, out)),
            _ => {}
        }
    }
    let mut out = HashSet::new();
    for s in body {
        match &s.kind {
            StmtKind::Import(aliases) | StmtKind::ImportFrom { names: aliases, .. } => {
                out.extend(aliases.iter().map(|a| a.asname.clone().unwrap_or_else(|| top_name(&a.name).into())));
            }
            StmtKind::Assign { targets: ts, .. } => ts.iter().for_each(|t| targets(t, &mut out)),
            StmtKind::AnnAssign { target, .. } => {
                out.insert(target.clone());
            }
            StmtKind::Def(d) => {
                out.insert(d.name.clone());
            }
            StmtKind::Class(c) => {
                out.insert(c.name.clone());
            }
            StmtKind::If { body, orelse, .. } => {
                out.extend(bound_names(body));
                out.extend(bound_names(orelse));
            }
            StmtKind::For { target, body, .. } => {
                targets(target, &mut out);
                out.extend(bound_names(body));
            }
            StmtKind::Return(_) | StmtKind::Raise(_) | StmtKind::Expr(_) => {}
        }
    }
    out
}

/// The name an import binds without `as`: `import aesthetic.geo` binds `aesthetic`, and
/// `from x import geo` binds `geo`, its whole name.
fn top_name(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// The names a module binds only by importing them, not re-exporting them as `a as a`.
fn imported_only(body: &[Stmt]) -> HashSet<&str> {
    let aliases = body.iter().flat_map(|s| match &s.kind {
        StmtKind::Import(aliases) | StmtKind::ImportFrom { names: aliases, .. } => aliases.as_slice(),
        _ => &[][..],
    });
    aliases
        .filter(|a| a.asname.as_deref() != Some(&a.name))
        .map(|a| a.asname.as_deref().unwrap_or_else(|| top_name(&a.name)))
        .collect()
}

/// The candidate nearest to `name` when close enough to be a typo of it.
fn closest<'n>(name: &str, candidates: impl IntoIterator<Item = &'n str>) -> Option<&'n str> {
    let most = (name.len() / 3).clamp(1, 2);
    candidates.into_iter().map(|c| (distance(name, c), c)).filter(|(d, _)| *d <= most).min().map(|(_, c)| c)
}

/// Levenshtein distance.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(x != *y)).min(row[j] + 1).min(above + 1);
            diagonal = above;
        }
    }
    row[b.len()]
}

/// `x[1]`, `x[-1]`: the index when it is written as a number.
fn literal_index(e: &Expr) -> Option<i64> {
    match &e.kind {
        ExprKind::Int(i) => Some(*i),
        ExprKind::Unary { op: "-", operand } => match operand.kind {
            ExprKind::Int(i) => Some(-i),
            _ => None,
        },
        _ => None,
    }
}
