use aes_ir::{Diagnostic, Severity};
use aesthetic_plusplus_agent::{Attempt, Counts, Take, metrics};

fn take(severities: &[Severity]) -> Take {
    let diag = |&severity| Diagnostic {
        code: "X".into(),
        severity,
        at: None,
        line: None,
        message: String::new(),
        expected: None,
        actual: None,
        hint: None,
    };
    let attempt =
        Attempt { diagnostics: severities.iter().map(diag).collect(), views: vec![], photo: None, scene: None };
    Take { program: String::new(), attempt, turns: 2, tokens: 10 }
}

#[test]
fn notes_are_neither_errors_nor_warnings() {
    let m = metrics(&[take(&[Severity::Error, Severity::Warning, Severity::Note]), take(&[Severity::Note])]);
    assert_eq!(m.best, Some(Counts { errors: 1, warnings: 1 }));
    assert_eq!(m.clean_takes, 1);
    assert_eq!((m.turns, m.tokens), (4, 20));
}
