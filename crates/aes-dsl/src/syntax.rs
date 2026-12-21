//! What the lexer produces and the parser consumes: tokens, and the tree of the Python subset
//! listed in the crate doc. Every node carries its [`Span`], so a later stage can report a line.
use aes_ir::{Code, Diagnostic};
use logos::{Lexer, Logos};

/// Byte offsets into the program source, `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    /// 1-based line of the span's start.
    pub fn line(self, source: &str) -> u32 {
        source.as_bytes()[..self.start as usize].iter().filter(|&&b| b == b'\n').count() as u32 + 1
    }

    /// The one way a stage reports a finding about program text; `message` says what is wrong,
    /// the code's hint says how to fix it.
    pub fn diagnostic(self, source: &str, code: &Code, message: impl Into<String>) -> Diagnostic {
        Diagnostic { line: Some(self.line(source)), ..Diagnostic::new(code, None, message) }
    }
}

impl From<(usize, usize)> for Span {
    fn from((start, end): (usize, usize)) -> Span {
        Span { start: start as u32, end: end as u32 }
    }
}

/// The error type `parser.lalrpop` names in its `extern` block. `lex` reports every lexical
/// problem as a diagnostic before the parser runs, so the parser never receives one.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct LexicalError;

fn text(lex: &mut Lexer<TokenKind>) -> String {
    lex.slice().to_owned()
}

/// One variant per terminal of `parser.lalrpop`, same names as the `Tok::X` of its `extern`
/// block (the grammar imports this type as `Tok`). The variants with no pattern (`Indent`, `Dedent`,
/// `TypeComment`, and the f/t-string `Middle` and `End`) are produced by the stateful wrapper
/// in `lex`, not by logos. `Bom`, `Ws`, `Comment` and `ExplicitLineJoining` are hidden
/// channel: `lex` drops them before the parser sees the stream.
#[derive(Logos, Debug, Clone, PartialEq, Eq)]
#[logos(error = LexicalError)]
// --- Identifiers (Python 3.14 UAX #31) ---
#[logos(subpattern id_start = r"[\p{XID_Start}_]")]
#[logos(subpattern id_continue = r"\p{XID_Continue}")]
// --- Integer literals ---
#[logos(subpattern non_zero_digit = r"[1-9]")]
#[logos(subpattern digit = r"[0-9]")]
#[logos(subpattern bin_digit = r"[01]")]
#[logos(subpattern oct_digit = r"[0-7]")]
#[logos(subpattern hex_digit = r"[0-9a-fA-F]")]
#[logos(subpattern dec_integer = r"(?&non_zero_digit)(?:_?(?&digit))*|0+(?:_?0)*")]
#[logos(subpattern bin_integer = r"0[bB](?:_?(?&bin_digit))+")]
#[logos(subpattern oct_integer = r"0[oO](?:_?(?&oct_digit))+")]
#[logos(subpattern hex_integer = r"0[xX](?:_?(?&hex_digit))+")]
#[logos(subpattern integer = r"(?&dec_integer)|(?&bin_integer)|(?&oct_integer)|(?&hex_integer)")]
// --- Floating-point & imaginary literals ---
#[logos(subpattern digit_part = r"(?&digit)(?:_?(?&digit))*")]
#[logos(subpattern fraction = r"\.(?&digit_part)")]
#[logos(subpattern exponent = r"[eE][+-]?(?&digit_part)")]
#[logos(subpattern point_float = r"(?&digit_part)?(?&fraction)|(?&digit_part)\.")]
#[logos(subpattern exponent_float = r"(?:(?&digit_part)|(?&point_float))(?&exponent)")]
#[logos(subpattern float_number = r"(?&point_float)|(?&exponent_float)")]
#[logos(subpattern imag_number = r"(?:(?&float_number)|(?&digit_part))[jJ]")]
// --- String literals ---
#[logos(subpattern string_prefix = r"[rRuU]")]
#[logos(subpattern string_escape_seq = r"\\(?:\r?\n|(?s:.))")]
#[logos(subpattern short_string_sq = r"'(?:[^'\\\r\n]|(?&string_escape_seq))*'")]
#[logos(subpattern short_string_dq = r#""(?:[^"\\\r\n]|(?&string_escape_seq))*""#)]
#[logos(subpattern long_string_sq = r"'''(?:[^'\\]|(?&string_escape_seq)|'{1,2}(?:[^'\\]|(?&string_escape_seq)))*'''")]
#[logos(subpattern long_string_dq = r#""""(?:[^"\\]|(?&string_escape_seq)|"{1,2}(?:[^"\\]|(?&string_escape_seq)))*""""#)]
#[logos(subpattern string_literal = r"(?&string_prefix)?(?:(?&short_string_sq)|(?&short_string_dq)|(?&long_string_sq)|(?&long_string_dq))")]
// --- Bytes literals (ASCII only) ---
#[logos(subpattern bytes_prefix = r"[bB]|[bB][rR]|[rR][bB]")]
#[logos(subpattern bytes_escape_seq = r"\\[\x00-\x7F]")]
#[logos(subpattern short_bytes_sq = r"'(?:[\x00-\x09\x0B-\x0C\x0E-\x26\x28-\x5B\x5D-\x7F]|(?&bytes_escape_seq))*'")]
#[logos(subpattern short_bytes_dq = r#""(?:[\x00-\x09\x0B-\x0C\x0E-\x21\x23-\x5B\x5D-\x7F]|(?&bytes_escape_seq))*""#)]
#[logos(subpattern long_bytes_sq = r"'''(?:[\x00-\x26\x28-\x5B\x5D-\x7F]|(?&bytes_escape_seq)|'{1,2}(?:[\x00-\x26\x28-\x5B\x5D-\x7F]|(?&bytes_escape_seq)))*'''")]
#[logos(subpattern long_bytes_dq = r#""""(?:[\x00-\x21\x23-\x5B\x5D-\x7F]|(?&bytes_escape_seq)|"{1,2}(?:[\x00-\x21\x23-\x5B\x5D-\x7F]|(?&bytes_escape_seq)))*""""#)]
#[logos(subpattern bytes_literal = r"(?:(?&bytes_prefix))(?:(?&short_bytes_sq)|(?&short_bytes_dq)|(?&long_bytes_sq)|(?&long_bytes_dq))")]
// --- Interpolated string prefixes (PEP 701 f-strings & PEP 750 t-strings) ---
#[logos(subpattern fstring_prefix = r"[fF]|[fF][rR]|[rR][fF]")]
#[logos(subpattern tstring_prefix = r"[tT]|[tT][rR]|[rR][tT]")]
#[logos(subpattern string_quotes = r#"'''|"""|'|\""#)]
pub enum TokenKind {
    // --- Synthetic tokens (emitted by a stateful wrapper) ---
    Indent,
    Dedent,
    TypeComment(String),
    FStringMiddle(String),
    FStringEnd(String),
    TStringMiddle(String),
    TStringEnd(String),

    // --- BOM ---
    #[token("\u{FEFF}")]
    Bom,

    // --- Delimiters & Operators ---
    #[token("(")]
    LParen,
    #[token("[")]
    LBracket,
    #[token("{")]
    LBrace,
    #[token(")")]
    RParen,
    #[token("]")]
    RBracket,
    #[token("}")]
    RBrace,
    #[token(".")]
    Dot,
    #[token(":")]
    Colon,
    #[token(",")]
    Comma,
    #[token(";")]
    Semi,
    #[token("+")]
    Plus,
    #[token("-")]
    Minus,
    #[token("*")]
    Star,
    #[token("/")]
    Slash,
    #[token("|")]
    VBar,
    #[token("&")]
    Amper,
    #[token("<")]
    Less,
    #[token(">")]
    Greater,
    #[token("=")]
    Equal,
    #[token("%")]
    Percent,
    #[token("==")]
    EqEqual,
    #[token("!=")]
    NotEqual,
    #[token("<=")]
    LessEqual,
    #[token(">=")]
    GreaterEqual,
    #[token("~")]
    Tilde,
    #[token("^")]
    CircumFlex,
    #[token("<<")]
    LeftShift,
    #[token(">>")]
    RightShift,
    #[token("**")]
    DoubleStar,
    #[token("+=")]
    PlusEqual,
    #[token("-=")]
    MinusEqual,
    #[token("*=")]
    StarEqual,
    #[token("/=")]
    SlashEqual,
    #[token("%=")]
    PercentEqual,
    #[token("&=")]
    AmperEqual,
    #[token("|=")]
    VBarEqual,
    #[token("^=")]
    CircumFlexEqual,
    #[token("<<=")]
    LeftShiftEqual,
    #[token(">>=")]
    RightShiftEqual,
    #[token("**=")]
    DoubleStarEqual,
    #[token("//")]
    DoubleSlash,
    #[token("//=")]
    DoubleSlashEqual,
    #[token("@")]
    At,
    #[token("@=")]
    AtEqual,
    #[token("->")]
    RArrow,
    #[token("...")]
    Ellipsis,
    #[token(":=")]
    ColonEqual,
    #[token("!")]
    Exclamation,

    // --- Keywords ---
    #[token("False")]
    False,
    #[token("await")]
    Await,
    #[token("else")]
    Else,
    #[token("import")]
    Import,
    #[token("pass")]
    Pass,
    #[token("None")]
    None,
    #[token("break")]
    Break,
    #[token("except")]
    Except,
    #[token("in")]
    In,
    #[token("raise")]
    Raise,
    #[token("True")]
    True,
    #[token("class")]
    Class,
    #[token("finally")]
    Finally,
    #[token("is")]
    Is,
    #[token("return")]
    Return,
    #[token("and")]
    And,
    #[token("continue")]
    Continue,
    #[token("for")]
    For,
    #[token("lambda")]
    Lambda,
    #[token("try")]
    Try,
    #[token("as")]
    As,
    #[token("def")]
    Def,
    #[token("from")]
    From,
    #[token("nonlocal")]
    Nonlocal,
    #[token("while")]
    While,
    #[token("assert")]
    Assert,
    #[token("del")]
    Del,
    #[token("global")]
    Global,
    #[token("not")]
    Not,
    #[token("with")]
    With,
    #[token("async")]
    Async,
    #[token("elif")]
    Elif,
    #[token("if")]
    If,
    #[token("or")]
    Or,
    #[token("yield")]
    Yield,

    // --- Soft Keywords ---
    #[token("type")]
    Type,
    #[token("match")]
    Match,
    #[token("case")]
    Case,
    #[token("_", priority = 3)]
    Underscore,

    // --- Identifiers ---
    #[regex(r"(?&id_start)(?&id_continue)*", text, priority = 1)]
    Name(String),

    // --- Numeric Literals ---
    #[regex(r"(?&integer)|(?&float_number)|(?&imag_number)", text)]
    Number(String),

    // --- String & Bytes Literals ---
    #[regex(r"(?&string_literal)|(?&bytes_literal)", text)]
    String(String),

    // --- Physical Lines & Hidden Channel Tokens ---
    #[regex(r"\r?\n")]
    Newline,

    #[regex(r"#[^\r\n]*", text, allow_greedy = true)]
    Comment(String),

    #[regex(r"[ \t\f]+", text)]
    Ws(String),

    #[regex(r"\\\r?\n")]
    ExplicitLineJoining,

    // --- Interpolated String Starts ---
    #[regex(r"(?:(?&fstring_prefix))(?&string_quotes)", text)]
    FStringStart(String),

    #[regex(r"(?:(?&tstring_prefix))(?&string_quotes)", text)]
    TStringStart(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spanned<T> {
    pub span: Span,
    pub value: T,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub span: Span,
    pub kind: StmtKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    /// `import a.b as c`; `name` is the dotted path.
    Import(Vec<Alias>),
    /// `from a.b import (c as d, ...)`. Always absolute.
    ImportFrom {
        module: String,
        names: Vec<Alias>,
    },
    /// `a = b = value`, `r, g, b = value`. Each target is a `Name`, or a `Tuple` of targets.
    Assign {
        targets: Vec<Expr>,
        value: Expr,
    },
    /// `name: annotation = value`
    AnnAssign {
        target: String,
        annotation: Expr,
        value: Option<Expr>,
    },
    Def(FunctionDef),
    Class(ClassDef),
    Return(Option<Expr>),
    If {
        test: Expr,
        body: Vec<Stmt>,
        orelse: Vec<Stmt>,
    },
    For {
        target: Expr,
        iter: Expr,
        body: Vec<Stmt>,
    },
    Raise(Expr),
    /// A call for effect, or a docstring.
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Alias {
    pub name: String,
    pub asname: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionDef {
    pub name: String,
    /// `def f[N: Node](...)`
    pub type_params: Vec<TypeParam>,
    pub params: Vec<Param>,
    pub returns: Option<Expr>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeParam {
    pub name: String,
    pub bound: Option<Expr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: String,
    pub annotation: Option<Expr>,
    pub default: Option<Expr>,
    pub kind: ParamKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    /// Positional or keyword.
    Normal,
    /// `*name`
    VarArgs,
    /// After `*` or `*name`: keyword only.
    KeywordOnly,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClassDef {
    pub name: String,
    pub bases: Vec<Expr>,
    pub body: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub span: Span,
    pub kind: ExprKind,
    /// 1 for a leaf, else one more than its deepest part. `parse::expr` keeps it at most
    /// `parse::MAX_DEPTH`, which bounds how deep every walk of the tree recurses.
    pub depth: u32,
}

impl ExprKind {
    /// The expressions directly inside this one.
    pub fn parts(&self) -> Vec<&Expr> {
        use ExprKind::*;
        match self {
            None | Bool(_) | Int(_) | Float(_) | Str(_) | Ellipsis | Name(_) => vec![],
            Attribute { value: e, .. } | Unary { operand: e, .. } | Starred(e) => vec![e],
            Call { func, args, keywords } => {
                std::iter::once(&**func).chain(args).chain(keywords.iter().map(|(_, e)| e)).collect()
            }
            Tuple(items) | List(items) => items.iter().collect(),
            Dict(pairs) => pairs.iter().flat_map(|(k, v)| [k, v]).collect(),
            Binary { left, right, .. } | BoolOp { left, right, .. } => vec![left, right],
            Compare { left, rest } => std::iter::once(&**left).chain(rest.iter().map(|(_, e)| e)).collect(),
            IfExp { test, body, orelse } => vec![test, body, orelse],
            Subscript { value, index } => vec![value, index],
            Slice { lower, upper } => lower.iter().chain(upper).map(|e| &**e).collect(),
            Comprehension { element, value, clauses, .. } => std::iter::once(&**element)
                .chain(value.as_deref())
                .chain(clauses.iter().flat_map(|c| [&c.target, &c.iter].into_iter().chain(&c.conditions)))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    /// `...`, which only `tuple[T, ...]` may hold.
    Ellipsis,
    Name(String),
    Attribute {
        value: Box<Expr>,
        attr: String,
    },
    /// `f(a, *b, k=v)`: a `Starred` among `args`.
    Call {
        func: Box<Expr>,
        args: Vec<Expr>,
        keywords: Vec<(String, Expr)>,
    },
    Tuple(Vec<Expr>),
    List(Vec<Expr>),
    Dict(Vec<(Expr, Expr)>),
    /// `-`, `+`, `not`
    Unary {
        op: &'static str,
        operand: Box<Expr>,
    },
    /// `+ - * / **`, and `|`, which only an annotation may hold.
    Binary {
        op: &'static str,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    /// `a or b`, `a and b`: short-circuit, so not a [`ExprKind::Binary`].
    BoolOp {
        and: bool,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    /// `0.0 <= v <= 1.0`: `left op0 e0 op1 e1 ...`, each operand evaluated once.
    Compare {
        left: Box<Expr>,
        rest: Vec<(&'static str, Expr)>,
    },
    IfExp {
        test: Box<Expr>,
        body: Box<Expr>,
        orelse: Box<Expr>,
    },
    Subscript {
        value: Box<Expr>,
        index: Box<Expr>,
    },
    /// `a[lower:upper]`; only ever the index of a [`ExprKind::Subscript`].
    Slice {
        lower: Option<Box<Expr>>,
        upper: Option<Box<Expr>>,
    },
    Starred(Box<Expr>),
    /// `[e for ...]`, `(e for ...)`, `{k: v for ...}` (`element` is `k`, `value` is `v`)
    Comprehension {
        kind: ComprehensionKind,
        element: Box<Expr>,
        value: Option<Box<Expr>>,
        clauses: Vec<Clause>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComprehensionKind {
    List,
    Generator,
    Dict,
}

/// `for target in iter if cond if cond`
#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    pub target: Expr,
    pub iter: Expr,
    pub conditions: Vec<Expr>,
}
