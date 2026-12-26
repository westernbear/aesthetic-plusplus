//! Runs a program (`docs/frontend-spec.md` §7): values, operators, calls, imports, and the
//! budgets. `lower` drives it and turns the `scene` it leaves into JSON.
//!
//! The checker has already refused every type error, so a type mismatch met here is reported
//! as a runtime error rather than trusted to be impossible.
use crate::builtins::{self, Builtin, Error, MathFn, Method, Receiver};
use crate::native::{self, Kind, Native, Omitted};
use crate::prelude::{self, Prelude};
use crate::syntax::{Clause, ComprehensionKind, Expr, ExprKind, FunctionDef, Module, ParamKind, Stmt, StmtKind};
use crate::{LIMIT_EXCEEDED, MAX_NESTING, RUNTIME_ERROR};
use aes_ir::schema::{Field, Ty};
use aes_ir::{Code, Diagnostic};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

// ponytail: fixed budgets, counted (never timed) so a limit trips at the same place on every
// machine. The examples use under 1% of each; raise them when a real program needs more.
/// Work: one step per expression node evaluated, and one per value an operation walks (an item
/// iterated, a key compared). Using them all takes about 1 s in a debug build.
const MAX_STEPS: u64 = 2_000_000;
/// Calls and generator loops in progress. Each level costs a few KB of stack.
const MAX_DEPTH: u32 = 64;
/// Elements of every tuple, list, dict, string and instance built, summed, which bounds what
/// is alive; and the most values one value may hold written out (its [`Shape`]'s weight).
const MAX_SIZE: u64 = 1_000_000;

#[derive(Clone)]
pub enum Value<'a> {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Rc<str>),
    Tuple(Rc<Held<Value<'a>>>),
    List(Rc<Held<Value<'a>>>),
    /// Insertion order; keys compared with `==`.
    Dict(Rc<Held<(Value<'a>, Value<'a>)>>),
    Instance(Rc<Instance<'a>>),
    /// A `Unit` native (`Length`) and its number.
    Unit(&'static str, f64),
    /// A `Wrapper` native (`Rgb`) and its inner value.
    Wrap(&'static str, Rc<Value<'a>>),
    Class(Rc<Class>),
    /// A native that is not a class: callable when a `Unit` or a `Wrapper`, otherwise a type.
    Native(&'static Native),
    /// A name that is only a type (`typing.Sequence`); annotations are never evaluated.
    Type,
    Func(Rc<Func<'a>>),
    Builtin(Builtin),
    Math(MathFn),
    Exception(Error, Rc<str>),
    Method(Method, Rc<Value<'a>>),
    Module(Rc<ModuleValue<'a>>),
    /// A generator expression, run each time something iterates it.
    Gen(Rc<Gen<'a>>),
}

/// What walking a whole value visits (`==`, `<`, lowering, dropping): how deep it nests, and
/// its weight, the values it holds written out, a part shared by several counted each time.
#[derive(Clone, Copy)]
pub struct Shape {
    pub depth: u32,
    pub weight: u64,
}

impl Shape {
    const LEAF: Shape = Shape { depth: 1, weight: 1 };

    fn holding<'v, 'a: 'v>(parts: impl IntoIterator<Item = &'v Value<'a>>) -> Shape {
        parts.into_iter().map(Value::shape).fold(Shape::LEAF, |s, p| Shape {
            depth: s.depth.max(p.depth + 1),
            weight: s.weight.saturating_add(p.weight),
        })
    }
}

impl Value<'_> {
    pub fn shape(&self) -> Shape {
        match self {
            Value::Str(s) => Shape { depth: 1, weight: 1 + s.len() as u64 },
            Value::Tuple(xs) | Value::List(xs) => xs.shape,
            Value::Dict(pairs) => pairs.shape,
            Value::Instance(i) => i.shape,
            Value::Gen(g) => g.shape,
            Value::Wrap(_, v) | Value::Method(_, v) => Shape::holding([&**v]),
            // A function's defaults can hold only functions defined before it, so a chain of
            // them is as long as the program, which `compile` bounds.
            _ => Shape::LEAF,
        }
    }
}

/// The items of a tuple, list or dict, with their shape worked out once.
pub struct Held<T> {
    shape: Shape,
    items: Box<[T]>,
}

impl<T> Deref for Held<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.items
    }
}

fn seq(items: Vec<Value<'_>>) -> Rc<Held<Value<'_>>> {
    Rc::new(Held { shape: Shape::holding(&items), items: items.into() })
}

fn dict<'a>(pairs: Vec<(Value<'a>, Value<'a>)>) -> Rc<Held<(Value<'a>, Value<'a>)>> {
    Rc::new(Held { shape: Shape::holding(pairs.iter().flat_map(|(k, v)| [k, v])), items: pairs.into() })
}

/// Refuses a value just built that nests too deep or holds too much written out.
fn admit(v: Value<'_>) -> R<Value<'_>> {
    let Shape { depth, weight } = v.shape();
    if depth > MAX_NESTING {
        return Err(fail(&LIMIT_EXCEEDED, format!("a value nests more than {MAX_NESTING} deep; build it flatter")));
    }
    if weight > MAX_SIZE {
        let message = format!("a value holds more than {MAX_SIZE} values written out; share fewer parts");
        return Err(fail(&LIMIT_EXCEEDED, message));
    }
    Ok(v)
}

pub struct Instance<'a> {
    pub class: Rc<Class>,
    /// In the order of [`Class::fields`].
    pub fields: Vec<Value<'a>>,
    shape: Shape,
}

impl<'a> Instance<'a> {
    fn new(class: Rc<Class>, fields: Vec<Value<'a>>) -> Rc<Self> {
        Rc::new(Instance { class, shape: Shape::holding(&fields), fields })
    }
}

/// A native class, or a `class` statement's subclass of one (`class Solid(Node)`), which
/// shares its fields.
pub struct Class {
    pub name: String,
    pub native: Option<&'static Native>,
    pub base: Option<Rc<Class>>,
}

impl Class {
    pub fn fields(&self) -> &'static [Field] {
        match self.native.map(|n| &n.kind) {
            Some(Kind::Class { fields, .. }) => fields,
            _ => &[],
        }
    }

    /// The JSON key and value a union variant adds to its object.
    pub fn tag(&self) -> Option<(&'static str, &'static str)> {
        match self.native.map(|n| &n.kind) {
            Some(Kind::Class { tag, .. }) => *tag,
            _ => None,
        }
    }

    fn is(self: &Rc<Class>, other: &Rc<Class>) -> bool {
        Rc::ptr_eq(self, other) || self.base.as_ref().is_some_and(|b| b.is(other))
    }
}

pub struct Func<'a> {
    def: &'a FunctionDef,
    module: Rc<ModuleValue<'a>>,
    /// Evaluated when the `def` ran, as in Python; one per parameter.
    defaults: Vec<Option<Value<'a>>>,
}

pub struct ModuleValue<'a> {
    pub name: String,
    pub names: RefCell<HashMap<&'a str, Value<'a>>>,
    /// The program itself: a runtime error takes the line of its statement being run.
    main: bool,
    /// An imported local user module: a runtime error reports `<module>: <message>` and its line.
    user: bool,
}

pub struct Gen<'a> {
    /// An `ExprKind::Comprehension` of kind `Generator`.
    expr: &'a Expr,
    env: Env<'a>,
    /// The first `for`'s iterable, run when the generator was made, as in Python.
    first: Value<'a>,
    shape: Shape,
}

impl<'a> Gen<'a> {
    /// Nothing compares or writes out a generator, so only its depth counts.
    fn new(expr: &'a Expr, env: Env<'a>, first: Value<'a>) -> Rc<Self> {
        let depth = Shape::holding(std::iter::once(&first).chain(env.layers.iter().flat_map(|l| l.values()))).depth;
        Rc::new(Gen { expr, env, first, shape: Shape { depth, weight: 1 } })
    }
}

#[derive(Clone)]
struct Env<'a> {
    /// A function's locals, then one layer per comprehension being run.
    layers: Vec<HashMap<&'a str, Value<'a>>>,
    module: Rc<ModuleValue<'a>>,
}

impl<'a> Env<'a> {
    /// The values its layers hold, which copying it copies.
    fn size(&self) -> u64 {
        self.layers.iter().map(|l| l.len() as u64).sum()
    }

    fn set(&mut self, name: &'a str, v: Value<'a>) {
        match self.layers.last_mut() {
            Some(layer) => layer.insert(name, v),
            None => self.module.names.borrow_mut().insert(name, v),
        };
    }
}

pub struct Fail {
    pub code: &'static Code,
    pub message: String,
    pub line: Option<u32>,
}

impl From<Fail> for Diagnostic {
    fn from(f: Fail) -> Diagnostic {
        Diagnostic { line: f.line, ..Diagnostic::new(f.code, None, f.message) }
    }
}

type R<T> = Result<T, Fail>;

fn fail(code: &'static Code, message: impl Into<String>) -> Fail {
    Fail { code, message: message.into(), line: None }
}

fn raise(e: Error, message: impl std::fmt::Display) -> Fail {
    fail(&RUNTIME_ERROR, format!("{}: {message}", e.name()))
}

enum Flow<'a> {
    Next,
    Return(Value<'a>),
}

pub struct Interp<'a> {
    prelude: &'a Prelude,
    /// The program's source, for the line of a runtime error.
    source: &'a str,
    modules: HashMap<String, Rc<ModuleValue<'a>>>,
    steps: u64,
    depth: u32,
    size: u64,
}

impl Drop for Interp<'_> {
    /// A module's functions hold the module; clearing the names breaks the cycle.
    fn drop(&mut self) {
        for m in self.modules.values() {
            m.names.borrow_mut().clear();
        }
    }
}

impl<'a> Interp<'a> {
    pub fn new(prelude: &'a Prelude, source: &'a str) -> Self {
        Interp { prelude, source, modules: HashMap::new(), steps: 0, depth: 0, size: 0 }
    }

    /// Runs the program and returns its module, whose names hold `scene`.
    pub fn run(&mut self, main: &'a Module) -> R<Rc<ModuleValue<'a>>> {
        let module =
            Rc::new(ModuleValue { name: "__main__".into(), names: RefCell::default(), main: true, user: false });
        self.modules.insert(module.name.clone(), module.clone());
        self.block(&mut Env { layers: vec![], module: module.clone() }, &main.body)?;
        Ok(module)
    }

    /// Counts `n` steps of work.
    fn charge(&mut self, n: u64) -> R<()> {
        self.steps = self.steps.saturating_add(n);
        if self.steps > MAX_STEPS {
            return Err(fail(
                &LIMIT_EXCEEDED,
                format!("the program ran more than {MAX_STEPS} steps; every loop must end"),
            ));
        }
        Ok(())
    }

    /// Runs `f` one call or generator loop deeper.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        if self.depth == MAX_DEPTH {
            return Err(fail(
                &LIMIT_EXCEEDED,
                format!(
                    "calls and generators nest more than {MAX_DEPTH} deep; a function may be calling itself without end"
                ),
            ));
        }
        self.depth += 1;
        let out = f(self);
        self.depth -= 1;
        out
    }

    /// Inserts or, for a key already there, replaces: a later key wins, as in Python.
    fn insert(&mut self, pairs: &mut Vec<(Value<'a>, Value<'a>)>, k: Value<'a>, v: Value<'a>) -> R<()> {
        // ponytail: keys are found by a scan, charged as if `k` were compared whole with each,
        // so a dict of n keys costs about n² steps to build; hash keys if programs need dicts
        // of more than a few hundred.
        self.charge((pairs.len() as u64).saturating_mul(k.shape().weight))?;
        match pairs.iter_mut().find(|(old, _)| eq(old, &k)) {
            Some(pair) => pair.1 = v,
            None => pairs.push((k, v)),
        }
        Ok(())
    }

    fn grow(&mut self, n: usize) -> R<()> {
        self.size += n as u64;
        if self.size > MAX_SIZE {
            return Err(fail(
                &LIMIT_EXCEEDED,
                format!("the program built more than {MAX_SIZE} elements; build fewer values"),
            ));
        }
        Ok(())
    }

    // --- Modules ---

    /// Loads a module once, on its first import. A module imported while it loads is returned
    /// as far as it got, as in Python.
    fn import(&mut self, name: &str) -> R<Rc<ModuleValue<'a>>> {
        if let Some(m) = self.modules.get(name) {
            return Ok(m.clone());
        }
        let user = self.prelude.is_user(name);
        let module = Rc::new(ModuleValue { name: name.into(), names: RefCell::default(), main: false, user });
        self.modules.insert(name.into(), module.clone());
        match name {
            builtins::IR => self.ir(&module),
            builtins::MATH_MODULE => {
                let mut names = module.names.borrow_mut();
                names.extend(builtins::MATH.iter().map(|(n, f)| (*n, Value::Math(*f))));
                names.extend(builtins::MATH_CONSTANTS.iter().map(|(n, x)| (*n, Value::Float(*x))));
            }
            builtins::TYPING => {
                module.names.borrow_mut().insert(builtins::SEQUENCE, Value::Type);
            }
            _ => {
                let source = self
                    .prelude
                    .module(name)
                    .ok_or_else(|| fail(&RUNTIME_ERROR, format!("ImportError: no module `{name}`")))?;
                self.block(&mut Env { layers: vec![], module: module.clone() }, &source.body)?;
            }
        }
        Ok(module)
    }

    fn ir(&mut self, module: &ModuleValue<'a>) {
        for n in native::natives() {
            let v = match n.kind {
                Kind::Class { .. } => Value::Class(Rc::new(Class { name: n.name.into(), native: Some(n), base: None })),
                _ => Value::Native(n),
            };
            module.names.borrow_mut().insert(n.name, v);
        }
        for (name, ty, json) in native::constants() {
            let v = from_json(module, &ty, &json);
            module.names.borrow_mut().insert(name, v);
        }
    }

    /// `package.name`: a binding of the module, else its submodule.
    fn member(&mut self, module: &ModuleValue<'a>, name: &str) -> R<Value<'a>> {
        let binding = module.names.borrow().get(name).cloned();
        prelude::member_in(self.prelude, binding.map(Ok), &module.name, name, |full| {
            self.import(full).map(Value::Module)
        })
        .transpose()?
        .ok_or_else(|| fail(&RUNTIME_ERROR, format!("ImportError: `{}` has no `{name}`", module.name)))
    }

    // --- Statements ---

    fn block(&mut self, env: &mut Env<'a>, body: &'a [Stmt]) -> R<Flow<'a>> {
        for s in body {
            if let Flow::Return(v) = self.stmt(env, s)? {
                return Ok(Flow::Return(v));
            }
        }
        Ok(Flow::Next)
    }

    fn stmt(&mut self, env: &mut Env<'a>, s: &'a Stmt) -> R<Flow<'a>> {
        let main = env.module.main;
        let user = env.module.user;
        let mod_name = if user { Some(env.module.name.clone()) } else { None };
        self.stmt_inner(env, s).map_err(|mut f| {
            if f.line.is_none() {
                if main {
                    f.line = Some(s.span.line(self.source));
                } else if let Some(name) = mod_name {
                    if let Some(src) = self.prelude.source(&name) {
                        f.line = Some(s.span.line(src));
                    }
                    f.message = format!("{name}: {}", f.message);
                }
            }
            f
        })
    }

    fn stmt_inner(&mut self, env: &mut Env<'a>, s: &'a Stmt) -> R<Flow<'a>> {
        match &s.kind {
            StmtKind::Import(aliases) => {
                for a in aliases {
                    let leaf = self.import(&a.name)?;
                    match &a.asname {
                        Some(n) => env.set(n, Value::Module(leaf)),
                        None => {
                            let top = a.name.split('.').next().expect("a dotted name has a first part");
                            let top_module = self.import(top)?;
                            env.set(top, Value::Module(top_module));
                        }
                    }
                }
            }
            StmtKind::ImportFrom { module, names } => {
                let m = self.import(module)?;
                for a in names {
                    let v = self.member(&m, &a.name)?;
                    env.set(a.asname.as_deref().unwrap_or(&a.name), v);
                }
            }
            StmtKind::Assign { targets, value } => {
                let v = self.eval(env, value)?;
                for t in targets {
                    self.bind(env, t, v.clone())?;
                }
            }
            StmtKind::AnnAssign { target, value, .. } => {
                if let Some(value) = value {
                    let v = self.eval(env, value)?;
                    env.set(target, v);
                }
            }
            StmtKind::Def(def) => {
                let mut defaults = vec![];
                for p in &def.params {
                    defaults.push(p.default.as_ref().map(|d| self.eval(env, d)).transpose()?);
                }
                let f = Func { def, module: env.module.clone(), defaults };
                env.set(&def.name, Value::Func(Rc::new(f)));
            }
            StmtKind::Class(c) => {
                let base = match c.bases.as_slice() {
                    [] => None,
                    [b] => match self.eval(env, b)? {
                        Value::Class(b) => Some(b),
                        other => {
                            return Err(raise(
                                Error::Type,
                                format!("a class's base must be a class, not {}", type_name(&other)),
                            ));
                        }
                    },
                    _ => return Err(raise(Error::Type, "a class has one base at most")),
                };
                let class = Class { name: c.name.clone(), native: base.as_ref().and_then(|b| b.native), base };
                env.set(&c.name, Value::Class(Rc::new(class)));
            }
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(env, e)?,
                    None => Value::None,
                };
                return Ok(Flow::Return(v));
            }
            StmtKind::If { test, body, orelse } => {
                let branch = if truthy(&self.eval(env, test)?) { body } else { orelse };
                return self.block(env, branch);
            }
            StmtKind::For { target, iter, body } => {
                let items = self.eval(env, iter)?;
                let mut out = None;
                self.iterate(&items, &mut |me, item| {
                    me.bind(env, target, item)?;
                    match me.block(env, body)? {
                        Flow::Next => Ok(true),
                        Flow::Return(v) => {
                            out = Some(v);
                            Ok(false)
                        }
                    }
                })?;
                return Ok(out.map_or(Flow::Next, Flow::Return));
            }
            StmtKind::Raise(e) => {
                return Err(match self.eval(env, e)? {
                    Value::Exception(kind, message) => raise(kind, message),
                    Value::Builtin(Builtin::Error(kind)) => fail(&RUNTIME_ERROR, kind.name()),
                    other => raise(Error::Type, format!("only an exception can be raised, not {}", type_name(&other))),
                });
            }
            StmtKind::Expr(e) => {
                self.eval(env, e)?;
            }
        }
        Ok(Flow::Next)
    }

    fn bind(&mut self, env: &mut Env<'a>, target: &'a Expr, v: Value<'a>) -> R<()> {
        match &target.kind {
            ExprKind::Name(n) => env.set(n, v),
            ExprKind::Tuple(targets) => {
                let items = self.collect(&v)?;
                if items.len() != targets.len() {
                    return Err(raise(
                        Error::Value,
                        format!("expected {} values to unpack, got {}", targets.len(), items.len()),
                    ));
                }
                for (t, item) in targets.iter().zip(items) {
                    self.bind(env, t, item)?;
                }
            }
            _ => return Err(raise(Error::Type, "only names and tuples of names can be assigned to")),
        }
        Ok(())
    }

    // --- Expressions ---

    fn eval(&mut self, env: &mut Env<'a>, e: &'a Expr) -> R<Value<'a>> {
        self.charge(1)?;
        Ok(match &e.kind {
            ExprKind::None => Value::None,
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::Int(i) => Value::Int(*i),
            ExprKind::Float(f) => Value::Float(*f),
            ExprKind::Str(s) => Value::Str(s.as_str().into()),
            ExprKind::Ellipsis => Value::Type,
            ExprKind::Name(n) => self.lookup(env, n)?,
            ExprKind::Attribute { value, attr } => {
                let v = self.eval(env, value)?;
                self.attribute(v, attr)?
            }
            ExprKind::Call { func, args, keywords } => {
                let f = self.eval(env, func)?;
                let args = self.items(env, args)?;
                let mut kws = vec![];
                for (k, v) in keywords {
                    kws.push((k.as_str(), self.eval(env, v)?));
                }
                self.call(f, args, kws)?
            }
            ExprKind::Tuple(items) => admit(Value::Tuple(seq(self.items(env, items)?)))?,
            ExprKind::List(items) => admit(Value::List(seq(self.items(env, items)?)))?,
            ExprKind::Dict(pairs) => {
                let mut out = vec![];
                for (k, v) in pairs {
                    let k = self.eval(env, k)?;
                    let v = self.eval(env, v)?;
                    self.insert(&mut out, k, v)?;
                }
                self.grow(out.len())?;
                admit(Value::Dict(dict(out)))?
            }
            ExprKind::Unary { op, operand } => unary(op, self.eval(env, operand)?)?,
            ExprKind::Binary { op, left, right } => {
                let a = self.eval(env, left)?;
                let b = self.eval(env, right)?;
                let v = binary(op, a, b)?;
                if matches!(v, Value::Str(_) | Value::Tuple(_) | Value::List(_)) {
                    self.grow(len(&v).unwrap_or(0))?;
                }
                admit(v)?
            }
            ExprKind::BoolOp { and, left, right } => {
                let a = self.eval(env, left)?;
                if truthy(&a) == *and { self.eval(env, right)? } else { a }
            }
            ExprKind::Compare { left, rest } => {
                let mut a = self.eval(env, left)?;
                for (op, e) in rest {
                    let b = self.eval(env, e)?;
                    self.charge(comparing(op, &a, &b))?;
                    if !compare(op, &a, &b)? {
                        return Ok(Value::Bool(false));
                    }
                    a = b;
                }
                Value::Bool(true)
            }
            ExprKind::IfExp { test, body, orelse } => {
                let branch = if truthy(&self.eval(env, test)?) { body } else { orelse };
                self.eval(env, branch)?
            }
            ExprKind::Subscript { value, index } => {
                let v = self.eval(env, value)?;
                match &index.kind {
                    ExprKind::Slice { lower, upper } => {
                        let mut bound =
                            |me: &mut Self, b: &'a Option<Box<Expr>>| b.as_ref().map(|b| me.eval(env, b)).transpose();
                        let (lo, hi) = (bound(self, lower)?, bound(self, upper)?);
                        if let Value::Str(_) = v {
                            self.charge(v.shape().weight)?;
                        }
                        let v = slice(&v, lo, hi)?;
                        self.grow(len(&v).unwrap_or(0))?;
                        v
                    }
                    _ => {
                        let i = self.eval(env, index)?;
                        // A dict's key and a string's character are found by a scan.
                        self.charge(match &v {
                            Value::Dict(pairs) => (pairs.len() as u64).saturating_mul(i.shape().weight),
                            Value::Str(_) => v.shape().weight,
                            _ => 0,
                        })?;
                        subscript(&v, &i)?
                    }
                }
            }
            ExprKind::Slice { .. } | ExprKind::Starred(_) => {
                return Err(raise(Error::Type, "this expression belongs inside [] or a call"));
            }
            ExprKind::Comprehension { kind: ComprehensionKind::Generator, clauses, .. } => {
                let first = self.eval(env, &clauses[0].iter)?;
                self.charge(env.size())?;
                admit(Value::Gen(Gen::new(e, env.clone(), first)))?
            }
            ExprKind::Comprehension { kind, element, value, clauses } => {
                let mut out = vec![];
                env.layers.push(HashMap::new());
                let run = self.clauses(env, clauses, None, &mut |me, env| {
                    let k = me.eval(env, element)?;
                    match value {
                        Some(v) => {
                            let v = me.eval(env, v)?;
                            out.push((k, v));
                        }
                        None => out.push((k, Value::None)),
                    }
                    me.grow(1)?;
                    Ok(true)
                });
                env.layers.pop();
                run?;
                match kind {
                    ComprehensionKind::Dict => {
                        let mut pairs = vec![];
                        for (k, v) in out {
                            self.insert(&mut pairs, k, v)?;
                        }
                        admit(Value::Dict(dict(pairs)))?
                    }
                    _ => admit(Value::List(seq(out.into_iter().map(|(k, _)| k).collect())))?,
                }
            }
        })
    }

    fn lookup(&mut self, env: &Env<'a>, name: &str) -> R<Value<'a>> {
        if let Some(v) = env.layers.iter().rev().find_map(|l| l.get(name)) {
            return Ok(v.clone());
        }
        if let Some(v) = env.module.names.borrow().get(name) {
            return Ok(v.clone());
        }
        builtins::builtin(name)
            .map(Value::Builtin)
            .ok_or_else(|| fail(&RUNTIME_ERROR, format!("NameError: `{name}` is not defined")))
    }

    /// Expressions in a display or a call, each `*e` expanded.
    fn items(&mut self, env: &mut Env<'a>, exprs: &'a [Expr]) -> R<Vec<Value<'a>>> {
        let mut out = vec![];
        for e in exprs {
            match &e.kind {
                ExprKind::Starred(inner) => {
                    let v = self.eval(env, inner)?;
                    out.extend(self.collect(&v)?);
                }
                _ => out.push(self.eval(env, e)?),
            }
        }
        self.grow(out.len())?;
        Ok(out)
    }

    /// Runs the `for` clauses of a comprehension, calling `f` for each binding that passes
    /// every `if`; `f` returns false to stop. The targets go to the top layer of `env`. `first`
    /// is the first clause's iterable when it has already run.
    fn clauses(
        &mut self,
        env: &mut Env<'a>,
        clauses: &'a [Clause],
        first: Option<Value<'a>>,
        f: &mut dyn FnMut(&mut Self, &mut Env<'a>) -> R<bool>,
    ) -> R<bool> {
        let Some((c, rest)) = clauses.split_first() else {
            return f(self, env);
        };
        let items = match first {
            Some(items) => items,
            None => self.eval(env, &c.iter)?,
        };
        self.iterate(&items, &mut |me, item| {
            me.bind(env, &c.target, item)?;
            for cond in &c.conditions {
                if !truthy(&me.eval(env, cond)?) {
                    return Ok(true);
                }
            }
            me.clauses(env, rest, None, f)
        })
    }

    /// Calls `f` with each item of an iterable; `f` returns false to stop. Returns false if it
    /// stopped.
    fn iterate(&mut self, v: &Value<'a>, f: &mut dyn FnMut(&mut Self, Value<'a>) -> R<bool>) -> R<bool> {
        match v {
            Value::Tuple(xs) | Value::List(xs) => {
                for x in xs.iter() {
                    self.charge(1)?;
                    if !f(self, x.clone())? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Value::Dict(pairs) => {
                for (k, _) in pairs.iter() {
                    self.charge(1)?;
                    if !f(self, k.clone())? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Value::Str(s) => {
                for c in s.chars() {
                    self.charge(1)?;
                    if !f(self, Value::Str(c.to_string().into()))? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Value::Gen(g) => {
                let ExprKind::Comprehension { element, clauses, .. } = &g.expr.kind else {
                    unreachable!("a generator holds a comprehension")
                };
                self.charge(g.env.size())?;
                let mut env = g.env.clone();
                env.layers.push(HashMap::new());
                let first = g.first.clone();
                self.nested(|me| {
                    me.clauses(&mut env, clauses, Some(first), &mut |me, env| {
                        let x = me.eval(env, element)?;
                        f(me, x)
                    })
                })
            }
            other => Err(raise(Error::Type, format!("{} is not iterable", type_name(other)))),
        }
    }

    fn collect(&mut self, v: &Value<'a>) -> R<Vec<Value<'a>>> {
        let mut out = vec![];
        self.iterate(v, &mut |_, x| {
            out.push(x);
            Ok(true)
        })?;
        Ok(out)
    }

    fn attribute(&mut self, v: Value<'a>, name: &str) -> R<Value<'a>> {
        let receiver = match &v {
            Value::Instance(i) => {
                if let Some(at) = i.class.fields().iter().position(|f| f.name == name) {
                    return Ok(i.fields[at].clone());
                }
                Receiver::Instance
            }
            Value::Module(m) => {
                let m = m.clone();
                return self.member(&m, name);
            }
            Value::Str(_) => Receiver::Str,
            Value::Dict(_) => Receiver::Dict,
            other => return Err(fail(&RUNTIME_ERROR, format!("AttributeError: {} has no `{name}`", type_name(other)))),
        };
        match builtins::method(receiver, name) {
            Some(m) => Ok(Value::Method(m, Rc::new(v))),
            None => Err(fail(&RUNTIME_ERROR, format!("AttributeError: {} has no `{name}`", type_name(&v)))),
        }
    }

    // --- Calls ---

    fn call(&mut self, f: Value<'a>, args: Vec<Value<'a>>, kws: Vec<(&'a str, Value<'a>)>) -> R<Value<'a>> {
        match f {
            Value::Func(func) => self.call_func(&func, args, kws),
            Value::Class(class) => {
                if !args.is_empty() {
                    return Err(raise(Error::Type, format!("{}(...) takes its fields by keyword", class.name)));
                }
                let empty = vec![None; class.fields().len()];
                self.construct(class, empty, kws)
            }
            Value::Native(n) => match (&n.kind, args.as_slice()) {
                (Kind::Unit, [x]) if kws.is_empty() => Ok(Value::Unit(n.name, number(x)?)),
                (Kind::Wrapper(_), [x]) if kws.is_empty() => admit(Value::Wrap(n.name, Rc::new(frozen(x.clone())))),
                _ => Err(raise(Error::Type, format!("{} takes one value", n.name))),
            },
            Value::Builtin(b) => self.builtin(b, args, kws),
            Value::Math(m) => match (args.as_slice(), kws.is_empty()) {
                ([x], true) => math(m, x),
                _ => Err(raise(Error::Type, "a math function takes one number")),
            },
            Value::Method(m, receiver) => self.method(m, &receiver, args, kws),
            other => Err(raise(Error::Type, format!("{} is not callable", type_name(&other)))),
        }
    }

    fn call_func(&mut self, func: &Func<'a>, args: Vec<Value<'a>>, kws: Vec<(&'a str, Value<'a>)>) -> R<Value<'a>> {
        let def = func.def;
        // Binding matches each keyword against every parameter.
        self.charge((def.params.len() as u64).saturating_mul(1 + kws.len() as u64))?;
        let mut locals: HashMap<&'a str, Value<'a>> = HashMap::new();
        let mut args = args.into_iter();
        for p in &def.params {
            match p.kind {
                ParamKind::Normal => {
                    if let Some(a) = args.next() {
                        locals.insert(&p.name, a);
                    }
                }
                ParamKind::VarArgs => {
                    locals.insert(&p.name, admit(Value::Tuple(seq(args.by_ref().collect())))?);
                }
                ParamKind::KeywordOnly => {}
            }
        }
        if args.next().is_some() {
            return Err(raise(Error::Type, format!("{}() takes fewer positional arguments", def.name)));
        }
        for (k, v) in kws {
            let Some(p) = def.params.iter().find(|p| p.name == k && p.kind != ParamKind::VarArgs) else {
                return Err(raise(Error::Type, format!("{}() has no parameter `{k}`", def.name)));
            };
            if locals.insert(&p.name, v).is_some() {
                return Err(raise(Error::Type, format!("{}() got `{k}` twice", def.name)));
            }
        }
        for (p, default) in def.params.iter().zip(&func.defaults) {
            if !locals.contains_key(p.name.as_str()) {
                let v =
                    default.clone().ok_or_else(|| raise(Error::Type, format!("{}() needs `{}`", def.name, p.name)))?;
                locals.insert(&p.name, v);
            }
        }
        let flow =
            self.nested(|me| me.block(&mut Env { layers: vec![locals], module: func.module.clone() }, &def.body))?;
        Ok(match flow {
            Flow::Return(v) => v,
            Flow::Next => Value::None,
        })
    }

    /// A class instance from `fields` (by position, `None` where not given) with `kws` on top.
    fn construct(
        &mut self,
        class: Rc<Class>,
        mut fields: Vec<Option<Value<'a>>>,
        kws: Vec<(&'a str, Value<'a>)>,
    ) -> R<Value<'a>> {
        let schema = class.fields();
        for (k, v) in kws {
            let Some(at) = schema.iter().position(|f| f.name == k) else {
                return Err(raise(Error::Type, format!("{} has no field `{k}`", class.name)));
            };
            fields[at] = Some(frozen(v));
        }
        let mut out = vec![];
        for (f, v) in schema.iter().zip(fields) {
            out.push(match (v, native::omitted(&f.ty)) {
                (Some(v), _) => v,
                (None, Some(Omitted::None)) => Value::None,
                (None, Some(Omitted::Empty)) => Value::Tuple(seq(vec![])),
                (None, None) => return Err(raise(Error::Type, format!("{}(...) needs `{}`", class.name, f.name))),
            });
        }
        self.grow(out.len())?;
        admit(Value::Instance(Instance::new(class, out)))
    }

    fn method(
        &mut self,
        m: Method,
        receiver: &Value<'a>,
        args: Vec<Value<'a>>,
        kws: Vec<(&'a str, Value<'a>)>,
    ) -> R<Value<'a>> {
        self.charge(text(&args))?;
        match (m, receiver, args.as_slice()) {
            (Method::StartsWith, Value::Str(s), [Value::Str(prefix)]) if kws.is_empty() => {
                Ok(Value::Bool(s.starts_with(&**prefix)))
            }
            (Method::Items, Value::Dict(pairs), []) if kws.is_empty() => {
                self.grow(pairs.len())?;
                admit(Value::List(seq(pairs
                    .iter()
                    .map(|(k, v)| Value::Tuple(seq(vec![k.clone(), v.clone()])))
                    .collect())))
            }
            (Method::Replace, Value::Instance(i), []) => {
                self.construct(i.class.clone(), i.fields.iter().cloned().map(Some).collect(), kws)
            }
            _ => Err(raise(Error::Type, format!("wrong arguments to `{m:?}`"))),
        }
    }

    /// Python's `range`, built whole.
    fn range(&mut self, start: i64, stop: i64, step: i64) -> R<Value<'a>> {
        let [start, stop, by] = [start, stop, step].map(i128::from);
        let count = match by {
            0 => return Err(raise(Error::Value, "range() arg 3 must not be zero")),
            1.. => (stop - start + by - 1) / by,
            _ => (start - stop - by - 1) / -by,
        };
        let count = count.clamp(0, i128::from(MAX_SIZE) + 1);
        self.grow(count as usize)?;
        admit(Value::Tuple(seq((0..count).map(|i| Value::Int((start + i * by) as i64)).collect())))
    }

    fn builtin(&mut self, b: Builtin, mut args: Vec<Value<'a>>, kws: Vec<(&'a str, Value<'a>)>) -> R<Value<'a>> {
        self.charge(text(&args))?;
        if let (Builtin::Int, [("base", second)]) | (Builtin::Round, [("ndigits", second)]) = (b, kws.as_slice()) {
            args.push(second.clone());
        } else if !kws.is_empty() {
            return Err(raise(Error::Type, format!("{b:?} takes no keyword arguments")));
        }
        Ok(match (b, args.as_slice()) {
            (Builtin::Float, [x]) => Value::Float(match x {
                Value::Str(s) => s
                    .trim()
                    .replace('_', "")
                    .parse()
                    .map_err(|_| raise(Error::Value, format!("could not convert string to float: {s:?}")))?,
                x => number(x)?,
            }),
            (Builtin::Int, [x]) => match x {
                Value::Int(i) => Value::Int(*i),
                Value::Bool(b) => Value::Int(*b as i64),
                Value::Float(f) => Value::Int(to_int(f.trunc())?),
                Value::Str(_) => return self.builtin(Builtin::Int, vec![x.clone(), Value::Int(10)], vec![]),
                other => return Err(raise(Error::Type, format!("int() cannot convert {}", type_name(other)))),
            },
            (Builtin::Int, [Value::Str(s), Value::Int(base)]) => {
                let digits = s.trim().replace('_', "");
                let parsed = u32::try_from(*base)
                    .ok()
                    .filter(|b| (2..=36).contains(b))
                    .and_then(|b| i64::from_str_radix(&digits, b).ok());
                Value::Int(
                    parsed.ok_or_else(|| {
                        raise(Error::Value, format!("invalid literal for int() with base {base}: {s:?}"))
                    })?,
                )
            }
            (Builtin::Len, [x]) => {
                Value::Int(len(x).ok_or_else(|| raise(Error::Type, format!("{} has no len()", type_name(x))))? as i64)
            }
            (Builtin::All, [x]) => {
                let mut all = true;
                self.iterate(x, &mut |_, item| {
                    all = truthy(&item);
                    Ok(all)
                })?;
                Value::Bool(all)
            }
            (Builtin::Tuple, [x]) => {
                let items = self.collect(x)?;
                self.grow(items.len())?;
                admit(Value::Tuple(seq(items)))?
            }
            (Builtin::Sorted, [x]) => {
                let mut items = self.collect(x)?;
                self.grow(items.len())?;
                let mut error = None;
                items.sort_by(|a, b| {
                    if error.is_some() {
                        return Ordering::Equal;
                    }
                    let cost = a.shape().weight.min(b.shape().weight);
                    match self.charge(cost).and_then(|()| order(a, b)) {
                        Ok(o) => o.unwrap_or(Ordering::Equal),
                        Err(e) => {
                            error = Some(e);
                            Ordering::Equal
                        }
                    }
                });
                if let Some(e) = error {
                    return Err(e);
                }
                admit(Value::List(seq(items)))?
            }
            (Builtin::Range, [Value::Int(stop)]) => self.range(0, *stop, 1)?,
            (Builtin::Range, [Value::Int(start), Value::Int(stop)]) => self.range(*start, *stop, 1)?,
            (Builtin::Range, [Value::Int(start), Value::Int(stop), Value::Int(step)]) => {
                self.range(*start, *stop, *step)?
            }
            (Builtin::Min | Builtin::Max, [_, ..]) => {
                let items = if let [x] = args.as_slice() { self.collect(x)? } else { args };
                let wanted = if b == Builtin::Min { Ordering::Less } else { Ordering::Greater };
                let mut best: Option<Value> = None;
                for x in items {
                    let better = match &best {
                        None => true,
                        Some(y) => {
                            self.charge(x.shape().weight.min(y.shape().weight))?;
                            order(&x, y)? == Some(wanted)
                        }
                    };
                    if better {
                        best = Some(x);
                    }
                }
                best.ok_or_else(|| raise(Error::Value, "min() and max() need at least one value"))?
            }
            (Builtin::Abs, [Value::Int(i)]) => Value::Int(i.checked_abs().ok_or_else(overflow)?),
            (Builtin::Abs, [Value::Float(f)]) => Value::Float(f.abs()),
            (Builtin::Round, [Value::Float(f)]) => Value::Int(to_int(f.round_ties_even())?),
            (Builtin::Round, [_, Value::Int(..0)]) => {
                return Err(raise(Error::Value, "round() takes 0 digits or more"));
            }
            (Builtin::Round, [Value::Int(i)] | [Value::Int(i), Value::Int(_)]) => Value::Int(*i),
            (Builtin::Round, [Value::Float(f), Value::Int(digits)]) => {
                // The decimal nearest the exact value, as Python rounds; no float has more places.
                let places = usize::try_from(*digits).unwrap_or(usize::MAX).min(1074);
                Value::Float(format!("{f:.places$}").parse().expect("a formatted float parses"))
            }
            (Builtin::IsInstance, [x, classes]) => {
                let classes = match classes {
                    Value::Tuple(cs) => cs.to_vec(),
                    c => vec![c.clone()],
                };
                let mut found = false;
                for c in classes {
                    let Value::Class(c) = c else {
                        return Err(raise(Error::Type, "isinstance() takes a class or a tuple of classes"));
                    };
                    found |= matches!(x, Value::Instance(i) if i.class.is(&c));
                }
                Value::Bool(found)
            }
            (Builtin::Error(kind), []) => Value::Exception(kind, "".into()),
            (Builtin::Error(kind), [Value::Str(m)]) => Value::Exception(kind, m.clone()),
            _ => return Err(raise(Error::Type, format!("wrong arguments to {b:?}"))),
        })
    }
}

/// A field or wrapper value as stored: a list becomes a tuple (`docs/frontend-spec.md` §7).
fn frozen(v: Value<'_>) -> Value<'_> {
    match v {
        Value::List(xs) => Value::Tuple(xs),
        v => v,
    }
}

/// A native constant from the IR's JSON, read by its schema type.
fn from_json<'a>(ir: &ModuleValue<'a>, ty: &Ty, json: &serde_json::Value) -> Value<'a> {
    let instance = |n: &'static Native| {
        let Some(Value::Class(class)) = ir.names.borrow().get(n.name).cloned() else {
            unreachable!("`aesthetic._ir` has the class `{}`", n.name)
        };
        let fields = class.fields().iter().map(|f| from_json(ir, &f.ty, &json[f.name])).collect();
        Value::Instance(Instance::new(class, fields))
    };
    match ty {
        Ty::Float => Value::Float(json.as_f64().expect("a float")),
        Ty::Int => Value::Int(json.as_i64().expect("an int")),
        Ty::Bool => Value::Bool(json.as_bool().expect("a bool")),
        Ty::Str => Value::Str(json.as_str().expect("a string").into()),
        Ty::Option(_) if json.is_null() => Value::None,
        Ty::Option(t) => from_json(ir, t, json),
        Ty::List(t) | Ty::Array(t, _) => {
            Value::Tuple(seq(json.as_array().expect("an array").iter().map(|j| from_json(ir, t, j)).collect()))
        }
        Ty::Named(def) => {
            let n = native::native(def().name).expect("every IR type is native");
            match &n.kind {
                Kind::Class { .. } => instance(n),
                Kind::Union(variants) => instance(
                    variants
                        .iter()
                        .map(|v| native::native(v).expect("a variant is native"))
                        .find(|v| matches!(v.kind, Kind::Class { tag: Some((key, tag)), .. } if json[key] == tag))
                        .expect("the JSON names a variant"),
                ),
                Kind::Alias | Kind::Literal(_) => Value::Str(json.as_str().expect("a string").into()),
                Kind::Unit => Value::Unit(n.name, json.as_f64().expect("a number")),
                Kind::Wrapper(inner) => Value::Wrap(n.name, Rc::new(from_json(ir, inner, json))),
            }
        }
    }
}

fn to_int(f: f64) -> R<i64> {
    if f.is_nan() {
        return Err(raise(Error::Value, "cannot convert NaN to an integer"));
    }
    if f >= -(2f64.powi(63)) && f < 2f64.powi(63) {
        Ok(f as i64)
    } else {
        Err(fail(&RUNTIME_ERROR, format!("OverflowError: {f} does not fit an integer")))
    }
}

fn number(v: &Value) -> R<f64> {
    match v {
        Value::Int(i) => Ok(*i as f64),
        Value::Float(f) => Ok(*f),
        other => Err(raise(Error::Type, format!("expected a number, not {}", type_name(other)))),
    }
}

fn math<'a>(m: MathFn, x: &Value<'a>) -> R<Value<'a>> {
    let x = number(x)?;
    let domain = || raise(Error::Value, "math domain error");
    let r = match m {
        MathFn::Radians => x * (std::f64::consts::PI / 180.0),
        MathFn::Degrees => x * (180.0 / std::f64::consts::PI),
        MathFn::Sin => x.sin(),
        MathFn::Cos => x.cos(),
        MathFn::Tan => x.tan(),
        MathFn::Sqrt => x.sqrt(),
        MathFn::Floor => return Ok(Value::Int(to_int(x.floor())?)),
        MathFn::Ceil => return Ok(Value::Int(to_int(x.ceil())?)),
        MathFn::Log if x <= 0.0 => return Err(domain()),
        MathFn::Log => x.ln(),
        MathFn::Exp => x.exp(),
        MathFn::Fabs => x.abs(),
        MathFn::IsFinite => return Ok(Value::Bool(x.is_finite())),
    };
    if r.is_nan() && !x.is_nan() {
        return Err(domain());
    }
    if r.is_infinite() && x.is_finite() {
        return Err(fail(&RUNTIME_ERROR, "OverflowError: math range error"));
    }
    Ok(Value::Float(r))
}

// --- Operators (`docs/frontend-spec.md` §7) ---

pub fn truthy(v: &Value) -> bool {
    match v {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Int(i) => *i != 0,
        Value::Float(f) => *f != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::Tuple(xs) | Value::List(xs) => !xs.is_empty(),
        Value::Dict(pairs) => !pairs.is_empty(),
        _ => true,
    }
}

fn len(v: &Value) -> Option<usize> {
    match v {
        Value::Str(s) => Some(s.chars().count()),
        Value::Tuple(xs) | Value::List(xs) => Some(xs.len()),
        Value::Dict(pairs) => Some(pairs.len()),
        _ => None,
    }
}

pub fn type_name(v: &Value) -> String {
    match v {
        Value::None => "None".into(),
        Value::Bool(_) => "bool".into(),
        Value::Int(_) => "int".into(),
        Value::Float(_) => "float".into(),
        Value::Str(_) => "str".into(),
        Value::Tuple(_) => "tuple".into(),
        Value::List(_) => "list".into(),
        Value::Dict(_) => "dict".into(),
        Value::Instance(i) => i.class.name.clone(),
        Value::Unit(n, _) | Value::Wrap(n, _) => n.to_string(),
        Value::Class(c) => format!("the class {}", c.name),
        Value::Native(n) => format!("the type {}", n.name),
        Value::Type => "a type".into(),
        Value::Func(f) => format!("the function {}", f.def.name),
        Value::Builtin(b) => format!("the builtin {b:?}"),
        Value::Math(m) => format!("math.{m:?}"),
        Value::Exception(e, _) => e.name().into(),
        Value::Method(m, _) => format!("the method {m:?}"),
        Value::Module(m) => format!("the module {}", m.name),
        Value::Gen(_) => "a generator".into(),
    }
}

/// What a builtin or a method reads of its arguments: every string, whole.
fn text(args: &[Value]) -> u64 {
    args.iter().filter(|a| matches!(a, Value::Str(_))).map(|a| a.shape().weight).sum()
}

/// At most how many values `a op b` walks.
fn comparing(op: &str, a: &Value, b: &Value) -> u64 {
    let (a, b) = (a.shape().weight, b.shape().weight);
    match op {
        "is" | "is not" => 0,
        "in" | "not in" => a.saturating_add(b),
        _ => a.min(b),
    }
}

fn unary<'a>(op: &str, v: Value<'a>) -> R<Value<'a>> {
    Ok(match (op, v) {
        ("not", v) => Value::Bool(!truthy(&v)),
        ("-", Value::Int(i)) => Value::Int(i.checked_neg().ok_or_else(overflow)?),
        ("-", Value::Float(f)) => Value::Float(-f),
        ("-", Value::Unit(n, x)) => Value::Unit(n, -x),
        ("+", v @ (Value::Int(_) | Value::Float(_) | Value::Unit(..))) => v,
        (op, v) => return Err(raise(Error::Type, format!("bad operand type for unary {op}: {}", type_name(&v)))),
    })
}

fn overflow() -> Fail {
    fail(&RUNTIME_ERROR, "OverflowError: the integer is beyond 64 bits")
}

fn binary<'a>(op: &str, a: Value<'a>, b: Value<'a>) -> R<Value<'a>> {
    use Value::{Float, Int, List, Str, Tuple, Unit};
    let zero = || raise(Error::ZeroDivision, "division by zero");
    Ok(match (op, &a, &b) {
        ("+", Int(x), Int(y)) => Int(x.checked_add(*y).ok_or_else(overflow)?),
        ("-", Int(x), Int(y)) => Int(x.checked_sub(*y).ok_or_else(overflow)?),
        ("*", Int(x), Int(y)) => Int(x.checked_mul(*y).ok_or_else(overflow)?),
        ("**", Int(x), Int(y)) if *y >= 0 => {
            Int(u32::try_from(*y).ok().and_then(|y| x.checked_pow(y)).ok_or_else(overflow)?)
        }
        ("**", Int(0), Int(_)) => return Err(raise(Error::ZeroDivision, "0 cannot be raised to a negative power")),
        ("+", Str(x), Str(y)) => Str(format!("{x}{y}").into()),
        ("+", Tuple(x), Tuple(y)) => Tuple(seq(x.iter().chain(y.iter()).cloned().collect())),
        ("+", List(x), List(y)) => List(seq(x.iter().chain(y.iter()).cloned().collect())),
        ("+", Unit(n, x), Unit(m, y)) if n == m => Unit(n, x + y),
        ("-", Unit(n, x), Unit(m, y)) if n == m => Unit(n, x - y),
        ("*", Unit(n, x), Int(_) | Float(_)) => Unit(n, x * number(&b)?),
        ("*", Int(_) | Float(_), Unit(n, y)) => Unit(n, number(&a)? * y),
        ("/", Unit(n, x), Int(_) | Float(_)) => match number(&b)? {
            0.0 => return Err(zero()),
            y => Unit(n, x / y),
        },
        (_, Int(_) | Float(_), Int(_) | Float(_)) => {
            let (x, y) = (number(&a)?, number(&b)?);
            Float(match op {
                "+" => x + y,
                "-" => x - y,
                "*" => x * y,
                "/" if y == 0.0 => return Err(zero()),
                "/" => x / y,
                "**" if x == 0.0 && y < 0.0 => {
                    return Err(raise(Error::ZeroDivision, "0.0 cannot be raised to a negative power"));
                }
                "**" if x < 0.0 && y.fract() != 0.0 => {
                    return Err(raise(Error::Value, "a negative number cannot be raised to a fractional power"));
                }
                "**" => x.powf(y),
                _ => return Err(raise(Error::Type, format!("unsupported operator {op}"))),
            })
        }
        _ => {
            return Err(raise(
                Error::Type,
                format!("unsupported operand types for {op}: {} and {}", type_name(&a), type_name(&b)),
            ));
        }
    })
}

fn compare<'a>(op: &str, a: &Value<'a>, b: &Value<'a>) -> R<bool> {
    Ok(match op {
        "==" => eq(a, b),
        "!=" => !eq(a, b),
        "in" => contains(b, a)?,
        "not in" => !contains(b, a)?,
        "is" => same(a, b),
        "is not" => !same(a, b),
        _ => {
            let Some(o) = order(a, b)? else { return Ok(false) };
            match op {
                "<" => o.is_lt(),
                "<=" => o.is_le(),
                ">" => o.is_gt(),
                ">=" => o.is_ge(),
                _ => unreachable!("the parser makes only these comparisons"),
            }
        }
    })
}

/// Python's `==`.
pub fn eq<'a>(a: &Value<'a>, b: &Value<'a>) -> bool {
    use Value::*;
    match (a, b) {
        (None, None) | (Type, Type) => true,
        (Int(_) | Float(_) | Bool(_), Int(_) | Float(_) | Bool(_)) => match (a, b) {
            (Int(x), Int(y)) => x == y,
            (Bool(x), Bool(y)) => x == y,
            _ => as_f64(a) == as_f64(b),
        },
        (Str(x), Str(y)) => x == y,
        (Tuple(x), Tuple(y)) | (List(x), List(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(x, y)| eq(x, y))
        }
        (Dict(x), Dict(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.iter().any(|(k2, v2)| eq(k, k2) && eq(v, v2)))
        }
        (Instance(x), Instance(y)) => {
            Rc::ptr_eq(&x.class, &y.class) && x.fields.iter().zip(&y.fields).all(|(x, y)| eq(x, y))
        }
        (Unit(n, x), Unit(m, y)) => n == m && x == y,
        (Wrap(n, x), Wrap(m, y)) => n == m && eq(x, y),
        (Class(x), Class(y)) => Rc::ptr_eq(x, y),
        (Native(x), Native(y)) => std::ptr::eq(*x, *y),
        (Func(x), Func(y)) => Rc::ptr_eq(x, y),
        (Builtin(x), Builtin(y)) => x == y,
        (Math(x), Math(y)) => x == y,
        (Exception(k, m), Exception(k2, m2)) => k == k2 && m == m2,
        (Module(x), Module(y)) => Rc::ptr_eq(x, y),
        (Gen(x), Gen(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

fn as_f64(v: &Value) -> f64 {
    match v {
        Value::Int(i) => *i as f64,
        Value::Float(f) => *f,
        Value::Bool(b) => *b as i64 as f64,
        _ => f64::NAN,
    }
}

/// Python's `is`, for what a program can tell apart: `None`, booleans, and shared values.
fn same<'a>(a: &Value<'a>, b: &Value<'a>) -> bool {
    match (a, b) {
        (Value::None, Value::None) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Instance(x), Value::Instance(y)) => Rc::ptr_eq(x, y),
        _ => matches!((a, b), (Value::Class(_), Value::Class(_)) | (Value::Module(_), Value::Module(_))) && eq(a, b),
    }
}

/// `a < b` and friends: numbers, strings, tuples and lists (lexicographic), the same unit.
/// `Ok(None)` when either is NaN.
fn order<'a>(a: &Value<'a>, b: &Value<'a>) -> R<Option<Ordering>> {
    use Value::*;
    Ok(match (a, b) {
        (Int(x), Int(y)) => Some(x.cmp(y)),
        (Int(_) | Float(_), Int(_) | Float(_)) => as_f64(a).partial_cmp(&as_f64(b)),
        (Str(x), Str(y)) => Some(x.cmp(y)),
        (Unit(n, x), Unit(m, y)) if n == m => x.partial_cmp(y),
        (Tuple(x), Tuple(y)) | (List(x), List(y)) => {
            for (x, y) in x.iter().zip(y.iter()) {
                if !eq(x, y) {
                    return order(x, y);
                }
            }
            Some(x.len().cmp(&y.len()))
        }
        _ => return Err(raise(Error::Type, format!("{} and {} cannot be ordered", type_name(a), type_name(b)))),
    })
}

fn contains<'a>(container: &Value<'a>, x: &Value<'a>) -> R<bool> {
    Ok(match (container, x) {
        (Value::Str(s), Value::Str(part)) => s.contains(&**part),
        (Value::Tuple(xs) | Value::List(xs), _) => xs.iter().any(|y| eq(x, y)),
        (Value::Dict(pairs), _) => pairs.iter().any(|(k, _)| eq(x, k)),
        _ => {
            return Err(raise(
                Error::Type,
                format!("`in` needs a str, tuple, list or dict, not {}", type_name(container)),
            ));
        }
    })
}

fn subscript<'a>(v: &Value<'a>, i: &Value<'a>) -> R<Value<'a>> {
    let at = |n: usize, what: &str| match i {
        Value::Int(i) => {
            let at = if *i < 0 { *i + n as i64 } else { *i };
            usize::try_from(at)
                .ok()
                .filter(|&at| at < n)
                .ok_or_else(|| raise(Error::Index, format!("{what} index out of range")))
        }
        other => Err(raise(Error::Type, format!("{what} indices must be integers, not {}", type_name(other)))),
    };
    match v {
        Value::Tuple(xs) => Ok(xs[at(xs.len(), "tuple")?].clone()),
        Value::List(xs) => Ok(xs[at(xs.len(), "list")?].clone()),
        Value::Str(s) => {
            let n = at(s.chars().count(), "string")?;
            Ok(Value::Str(s.chars().nth(n).expect("in range").to_string().into()))
        }
        Value::Dict(pairs) => {
            pairs.iter().find(|(k, _)| eq(k, i)).map(|(_, v)| v.clone()).ok_or_else(|| raise(Error::Key, key_text(i)))
        }
        other => Err(raise(Error::Type, format!("{} cannot be indexed", type_name(other)))),
    }
}

fn key_text(k: &Value) -> String {
    match k {
        Value::Str(s) => format!("{s:?}"),
        Value::Int(i) => i.to_string(),
        other => type_name(other),
    }
}

/// `v[lo:hi]` with Python's clamping and negative bounds.
fn slice<'a>(v: &Value<'a>, lo: Option<Value<'a>>, hi: Option<Value<'a>>) -> R<Value<'a>> {
    let n = len(v)
        .filter(|_| !matches!(v, Value::Dict(_)))
        .ok_or_else(|| raise(Error::Type, format!("{} cannot be sliced", type_name(v))))? as i64;
    let bound = |b: Option<Value>, default: i64| match b {
        None => Ok(default),
        Some(Value::Int(i)) => Ok(if i < 0 { (i + n).max(0) } else { i.min(n) }),
        Some(other) => Err(raise(Error::Type, format!("slice bounds must be integers, not {}", type_name(&other)))),
    };
    let (lo, hi) = (bound(lo, 0)? as usize, bound(hi, n)? as usize);
    let hi = hi.max(lo);
    Ok(match v {
        Value::Str(s) => Value::Str(s.chars().skip(lo).take(hi - lo).collect::<String>().into()),
        Value::Tuple(xs) => Value::Tuple(seq(xs[lo..hi].to_vec())),
        Value::List(xs) => Value::List(seq(xs[lo..hi].to_vec())),
        _ => unreachable!("only these have a len"),
    })
}
