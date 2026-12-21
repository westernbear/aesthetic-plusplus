use crate::SYNTAX_ERROR;
use crate::parser::FileInputParser;
use crate::syntax::{Expr, ExprKind, LexicalError, Module, Param, ParamKind, Span, Spanned, Stmt, StmtKind, TokenKind};
use aes_ir::Diagnostic;
use lalrpop_util::{ErrorRecovery, ParseError};

/// Tokens to the tree of the subset (`docs/frontend-spec.md` §3). A construct outside the
/// subset is a `DSL007` naming the construct, not a generic "unexpected token"; a syntax error
/// skips to the end of its line, so one run reports several, one per line.
pub fn parse(tokens: &[Spanned<TokenKind>], source: &str) -> Result<Module, Vec<Diagnostic>> {
    let mut errors = vec![];
    let stream =
        tokens.iter().map(|t| Ok::<_, LexicalError>((t.span.start as usize, t.value.clone(), t.span.end as usize)));
    let module = FileInputParser::new().parse(source, &mut errors, stream);
    match &module {
        Ok(module) => nested(&module.body, true, &mut errors),
        Err(e) => errors.push(describe(source, e)),
    }
    errors.sort_by_key(|e| e.span.start);
    let mut found: Vec<Diagnostic> = vec![];
    for e in errors {
        let d = e.span.diagnostic(source, &SYNTAX_ERROR, e.value);
        if found.last().is_none_or(|last| last.line != d.line) {
            found.push(d);
        }
    }
    match module {
        Ok(module) if found.is_empty() => Ok(module),
        _ => Err(found),
    }
}

/// `def` and `class` at module level only, and a class body that is a docstring.
fn nested(body: &[Stmt], top: bool, errors: &mut Vec<Spanned<String>>) {
    for s in body {
        let refuse =
            |errors: &mut Vec<Spanned<String>>, m: &str| errors.push(Spanned { span: s.span, value: m.into() });
        match &s.kind {
            StmtKind::Def(_) | StmtKind::Class(_) if !top => {
                refuse(errors, "`def` and `class` are allowed at module level only; define it there")
            }
            StmtKind::Def(f) => nested(&f.body, false, errors),
            StmtKind::Class(c)
                if !matches!(
                    c.body.as_slice(),
                    [Stmt { kind: StmtKind::Expr(Expr { kind: ExprKind::Str(_), .. }), .. }]
                ) =>
            {
                refuse(errors, "a class body holds only a docstring; the class takes its fields from its base")
            }
            StmtKind::If { body, orelse, .. } => {
                nested(body, false, errors);
                nested(orelse, false, errors);
            }
            StmtKind::For { body, .. } => nested(body, false, errors),
            _ => {}
        }
    }
}

fn describe(source: &str, e: &ParseError<usize, TokenKind, LexicalError>) -> Spanned<String> {
    let at = |l: usize, r: usize| Span::from((l, r));
    match e {
        ParseError::UnrecognizedToken { token: (l, tok, r), expected } => {
            let found = match tok {
                TokenKind::Newline => "the end of the line".to_string(),
                TokenKind::Indent => "an indented block".to_string(),
                TokenKind::Dedent => "the end of the block".to_string(),
                _ => format!("`{}`", &source[*l..*r]),
            };
            // Terminal names as a reader knows them; the soft keywords and the tokens `lex` never
            // passes on go, and a list long enough to mean "an expression" is not spelled out.
            let expected: Vec<String> = expected
                .iter()
                .filter_map(|x| match x.trim_matches('"') {
                    "NAME" => Some("a name".into()),
                    "NUMBER" => Some("a number".into()),
                    "STRING" => Some("a string".into()),
                    "NEWLINE" => Some("the end of the line".into()),
                    "INDENT" => Some("an indented block".into()),
                    "type" | "case" | "_" | "match" | "DEDENT" => None,
                    t if t.chars().next().is_some_and(char::is_uppercase) && t.contains('_') => None,
                    t => Some(format!("`{t}`")),
                })
                .collect();
            let message = match expected.as_slice() {
                [] => format!("unexpected {found}"),
                [one] => format!("unexpected {found}; expected {one}"),
                more if more.len() <= 6 => format!("unexpected {found}; expected one of {}", more.join(", ")),
                _ => format!("unexpected {found}"),
            };
            Spanned { span: at(*l, *r), value: message }
        }
        ParseError::UnrecognizedEof { location, .. } => Spanned {
            span: at(*location, *location),
            value: "the program ends inside an unfinished statement; is a bracket left open?".into(),
        },
        ParseError::ExtraToken { token: (l, _, r) } => {
            Spanned { span: at(*l, *r), value: format!("unexpected `{}`", &source[*l..*r]) }
        }
        ParseError::InvalidToken { location } => {
            Spanned { span: at(*location, *location), value: "invalid token".into() }
        }
        ParseError::User { .. } => unreachable!("`lex` reports every lexical error before the parser runs"),
    }
}

// --- What the grammar's actions call ---

/// A parameter as written, before `params` gives it its [`ParamKind`].
pub enum ParamItem {
    Param {
        name: String,
        annotation: Option<Expr>,
        default: Option<Expr>,
    },
    /// `/`
    Slash,
    /// `*` or `*name: T`
    Star(Option<(String, Option<Expr>)>),
    /// `**name`
    DoubleStar,
}

/// A call argument as written.
pub enum Arg {
    /// Positional, or `*e`.
    Pos(Expr),
    Keyword(String, Expr),
    /// `**e`
    DoubleStar(Span),
}

/// How deep an expression may nest. Checking and running it recurse once per level, so this
/// and `lex::MAX_BLOCKS` bound how deep a program can make them recurse.
pub const MAX_DEPTH: u32 = 100;

/// An expression, or a stand-in reported as too deep: it is refused while it is built, so no
/// tree deeper than `MAX_DEPTH` exists, not even one the parser drops while recovering.
pub fn expr(errors: &mut Vec<Spanned<String>>, l: usize, kind: ExprKind, r: usize) -> Expr {
    let span = Span::from((l, r));
    let depth = 1 + kind.parts().iter().map(|e| e.depth).max().unwrap_or(0);
    if depth > MAX_DEPTH {
        let message = format!("this expression nests more than {MAX_DEPTH} deep; name some of its parts");
        errors.push(Spanned { span, value: message });
        return Expr { span, kind: ExprKind::None, depth: 1 };
    }
    Expr { span, kind, depth }
}

pub fn stmt(l: usize, kind: StmtKind, r: usize) -> Stmt {
    Stmt { span: Span::from((l, r)), kind }
}

/// Reports a construct outside the language and stands in for it.
pub fn not_in(errors: &mut Vec<Spanned<String>>, l: usize, r: usize, message: &str) -> Expr {
    errors.push(Spanned { span: Span::from((l, r)), value: message.into() });
    expr(errors, l, ExprKind::None, r)
}

pub fn not_in_stmt(errors: &mut Vec<Spanned<String>>, l: usize, r: usize, message: &str) -> Stmt {
    let e = not_in(errors, l, r, message);
    stmt(l, StmtKind::Expr(e), r)
}

pub fn recover(source: &str, errors: &mut Vec<Spanned<String>>, e: ErrorRecovery<usize, TokenKind, LexicalError>) {
    errors.push(describe(source, &e.error));
}

/// `a, b` and `a,` are tuples; a lone `a` is itself.
pub fn sequence(
    errors: &mut Vec<Spanned<String>>,
    l: usize,
    (mut items, trailing): (Vec<Expr>, bool),
    r: usize,
) -> Expr {
    if items.len() == 1 && !trailing {
        let e = items.pop().expect("one item");
        if matches!(e.kind, ExprKind::Starred(_)) {
            return not_in(errors, l, r, "a starred expression belongs inside a tuple, list or call");
        }
        return e;
    }
    expr(errors, l, ExprKind::Tuple(items), r)
}

/// What can be assigned to: a name, or a tuple of targets (a list of targets becomes one).
pub fn target(errors: &mut Vec<Spanned<String>>, e: Expr) -> Expr {
    let (l, r) = (e.span.start as usize, e.span.end as usize);
    match e.kind {
        ExprKind::Name(_) => e,
        ExprKind::Tuple(items) | ExprKind::List(items) => {
            let items = items.into_iter().map(|t| target(errors, t)).collect();
            Expr { span: e.span, kind: ExprKind::Tuple(items), depth: e.depth }
        }
        ExprKind::Starred(_) => {
            not_in(errors, l, r, "a starred target is not in the language; index the tuple instead")
        }
        ExprKind::Attribute { .. } | ExprKind::Subscript { .. } => not_in(
            errors,
            l,
            r,
            "assignment to an attribute or an item is not in the language; values never change, so build a new one (`x.replace(...)`)",
        ),
        _ => not_in(errors, l, r, "only a name or a tuple of names can be assigned to"),
    }
}

pub fn params(errors: &mut Vec<Spanned<String>>, items: Vec<Spanned<ParamItem>>) -> Vec<Param> {
    let mut kind = ParamKind::Normal;
    let mut defaults = false;
    let mut out = vec![];
    for Spanned { span, value } in items {
        let mut refuse = |m: &str| errors.push(Spanned { span, value: m.into() });
        match value {
            ParamItem::Param { name, annotation, default } => {
                if kind == ParamKind::Normal {
                    if default.is_some() {
                        defaults = true;
                    } else if defaults {
                        refuse("a parameter without a default cannot follow one with a default");
                    }
                }
                out.push(Param { name, annotation, default, kind });
            }
            ParamItem::Star(var) => {
                if kind != ParamKind::Normal {
                    refuse("`*` appears twice");
                }
                kind = ParamKind::KeywordOnly;
                if let Some((name, annotation)) = var {
                    out.push(Param { name, annotation, default: None, kind: ParamKind::VarArgs });
                }
            }
            ParamItem::Slash => refuse("positional-only parameters (`/`) are not in the language"),
            ParamItem::DoubleStar => refuse("`**` parameters are not in the language; name each keyword"),
        }
    }
    out
}

pub fn call(errors: &mut Vec<Spanned<String>>, l: usize, func: Expr, items: Vec<Arg>, r: usize) -> Expr {
    let (mut args, mut keywords) = (vec![], vec![]);
    for item in items {
        match item {
            Arg::Pos(e) => {
                if !keywords.is_empty() && !matches!(e.kind, ExprKind::Starred(_)) {
                    errors.push(Spanned {
                        span: e.span,
                        value: "a positional argument cannot follow a keyword argument".into(),
                    });
                }
                args.push(e);
            }
            Arg::Keyword(name, e) => keywords.push((name, e)),
            Arg::DoubleStar(span) => errors.push(Spanned {
                span,
                value: "`**` arguments are not in the language; pass each keyword by name".into(),
            }),
        }
    }
    expr(errors, l, ExprKind::Call { func: Box::new(func), args, keywords }, r)
}
