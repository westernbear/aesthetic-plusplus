use crate::SYNTAX_ERROR;
use crate::syntax::{ExprKind, Span, Spanned, TokenKind};
use aes_ir::Diagnostic;
use logos::Logos;

/// How many blocks may be open at once. Checking and running a block recurse into it, so
/// this and `parse::MAX_DEPTH` bound how deep a program can make them recurse.
pub const MAX_BLOCKS: usize = 100;

/// Source text to tokens (`docs/frontend-spec.md` §2): the logos tokens with the hidden
/// channel dropped, `Newline` only where a logical line ends, `Indent`/`Dedent` from the
/// leading spaces, strings decoded, numbers checked. Syntax errors are `DSL007`; the lexer
/// reports all it finds, one per line.
pub fn lex(source: &str) -> Result<Vec<Spanned<TokenKind>>, Vec<Diagnostic>> {
    let mut lex = TokenKind::lexer(source);
    let mut out: Vec<Spanned<TokenKind>> = vec![];
    let mut errors: Vec<Diagnostic> = vec![];
    let mut error = |span: Span, message: String| {
        if errors.last().is_none_or(|d| d.line != Some(span.line(source))) {
            errors.push(span.diagnostic(source, &SYNTAX_ERROR, message));
        }
    };
    let mut indents = vec![0u32];
    // The opening brackets not yet closed; inside one, a line break is not a `Newline`.
    let mut open: Vec<Span> = vec![];
    // The leading spaces of the physical line, while no token of it has been seen.
    let mut leading: Option<(Span, u32)> = Some((Span { start: 0, end: 0 }, 0));
    // Index in `out` of the logical line's first token, past its Indent or Dedents.
    let mut line_start = 0;

    while let Some(tok) = lex.next() {
        let span = Span::from((lex.span().start, lex.span().end));
        let kind = match tok {
            Ok(TokenKind::Bom | TokenKind::Comment(_)) => continue,
            Ok(TokenKind::Ws(ws)) => {
                if let Some((_, 0)) = leading {
                    if ws.contains(['\t', '\x0c']) {
                        error(span, "indentation is spaces only; this line has a tab".into());
                    }
                    leading = Some((span, ws.len() as u32));
                }
                continue;
            }
            Ok(TokenKind::Newline) => {
                if open.is_empty() && line_start < out.len() {
                    end_line(&mut out[line_start..]);
                    out.push(Spanned { span, value: TokenKind::Newline });
                    line_start = out.len();
                }
                if open.is_empty() {
                    leading = Some((Span { start: span.end, end: span.end }, 0));
                }
                continue;
            }
            Ok(TokenKind::ExplicitLineJoining) => {
                error(
                    span,
                    "a backslash continuation is not in the language; break the line inside ( ) instead".into(),
                );
                continue;
            }
            Ok(TokenKind::FStringStart(p) | TokenKind::TStringStart(p)) => {
                let quote = p.trim_start_matches(char::is_alphabetic);
                let what = if p.contains(['t', 'T']) { "t-strings" } else { "f-strings" };
                error(span, format!("{what} are not in the language; join strings with +"));
                let rest = lex.remainder();
                lex.bump(rest.find(quote).map_or(rest.len(), |i| i + quote.len()));
                TokenKind::String(String::new())
            }
            Ok(TokenKind::String(raw)) => TokenKind::String(string(&raw).unwrap_or_else(|e| {
                error(span, e);
                String::new()
            })),
            Ok(TokenKind::Number(text)) => {
                if let Err(e) = number(&text) {
                    error(span, e);
                }
                TokenKind::Number(text.replace('_', ""))
            }
            Ok(TokenKind::Name(name)) if !name.is_ascii() => {
                error(span, format!("identifiers are ASCII; `{name}` is not"));
                TokenKind::Name(name)
            }
            Ok(kind) => kind,
            Err(_) => {
                let bad = lex.slice();
                let message = if bad.starts_with(['"', '\'']) {
                    let rest = lex.remainder();
                    lex.bump(rest.find('\n').unwrap_or(rest.len()));
                    "this string is never closed".to_string()
                } else {
                    format!("`{bad}` is not in the language")
                };
                error(span, message);
                continue;
            }
        };
        if let Some((ws, width)) = leading.take()
            && open.is_empty()
        {
            let top = *indents.last().expect("the stack holds level 0");
            if width > top {
                indents.push(width);
                if indents.len() > MAX_BLOCKS + 1 {
                    error(ws, format!("blocks nest more than {MAX_BLOCKS} deep; move the inner ones into a function"));
                }
                out.push(Spanned { span: ws, value: TokenKind::Indent });
            }
            while width < *indents.last().expect("the stack holds level 0") {
                indents.pop();
                out.push(Spanned { span: ws, value: TokenKind::Dedent });
            }
            if width != *indents.last().expect("the stack holds level 0") {
                error(ws, "this indentation matches no enclosing block".into());
            }
            line_start = out.len();
        }
        match kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => open.push(span),
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                open.pop();
            }
            _ => {}
        }
        out.push(Spanned { span, value: kind });
    }

    if let Some(&bracket) = open.first() {
        error(bracket, format!("this `{}` is never closed", &source[bracket.start as usize..bracket.end as usize]));
    }
    let end = Span { start: source.len() as u32, end: source.len() as u32 };
    if line_start < out.len() {
        end_line(&mut out[line_start..]);
        out.push(Spanned { span: end, value: TokenKind::Newline });
    }
    for _ in 1..indents.len() {
        out.push(Spanned { span: end, value: TokenKind::Dedent });
    }
    if errors.is_empty() { Ok(out) } else { Err(errors) }
}

/// `match` is the statement keyword only on a line that ends in `:`; anywhere else it is a
/// name (`docs/frontend-spec.md` §3, the LR(1) note on `NameExceptUnderscore`).
fn end_line(line: &mut [Spanned<TokenKind>]) {
    let statement = line.last().is_some_and(|t| t.value == TokenKind::Colon);
    for (i, t) in line.iter_mut().enumerate() {
        if t.value == TokenKind::Match && !(i == 0 && statement) {
            t.value = TokenKind::Name("match".into());
        }
    }
}

/// The value of a number literal: `Int` or `Float`. `lex` reports the `Err`; the parser,
/// which runs only when `lex` found nothing, takes the `Ok`.
pub fn number(text: &str) -> Result<ExprKind, String> {
    let digits = text.replace('_', "");
    let lower = digits.to_ascii_lowercase();
    if lower.ends_with('j') {
        Err("complex numbers are not in the language".into())
    } else if lower.starts_with("0x") || lower.starts_with("0o") || lower.starts_with("0b") {
        Err("hex, octal and binary numbers are not in the language; write it in decimal".into())
    } else if lower.contains(['.', 'e']) {
        Ok(ExprKind::Float(digits.parse().map_err(|_| format!("`{text}` is not a number"))?))
    } else {
        Ok(ExprKind::Int(digits.parse().map_err(|_| format!("`{text}` is beyond the 64-bit integer range"))?))
    }
}

/// A string literal's value, from its source text with quotes.
fn string(raw: &str) -> Result<String, String> {
    let prefix = &raw[..raw.find(['\'', '"']).expect("a string literal has a quote")];
    if !prefix.is_empty() {
        let what = if prefix.contains(['b', 'B']) { "bytes literals" } else { "string prefixes" };
        return Err(format!("{what} (`{prefix}`) are not in the language"));
    }
    let quote = if raw.starts_with("'''") || raw.starts_with("\"\"\"") { 3 } else { 1 };
    let body = &raw[quote..raw.len() - quote];
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {}
            '\\' => {
                let e = chars.next().expect("the lexer matched a whole escape");
                match e {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '0' => out.push('\0'),
                    '\\' | '\'' | '"' => out.push(e),
                    '\n' => {}
                    '\r' => {
                        chars.next();
                    }
                    'x' | 'u' | 'U' => {
                        let len = match e {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let hex: String = chars.by_ref().take(len).collect();
                        let code = u32::from_str_radix(&hex, 16).ok().filter(|_| hex.len() == len);
                        out.push(
                            code.and_then(char::from_u32)
                                .ok_or_else(|| format!("`\\{e}{hex}` is not a valid escape"))?,
                        );
                    }
                    _ => return Err(format!("`\\{e}` is not an escape in the language")),
                }
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}
