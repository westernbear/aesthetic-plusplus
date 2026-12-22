use aes_ir::{Diagnostic, Severity};
use aesthetic_plusplus_dsl::locate;

#[test]
fn diagnostics_point_at_the_line_that_names_their_id() {
    let source = "a = 1\nhero = ae.geo.sphere('hero', radius=cm(4))\ntitle = ae.text.overlay(\"title\", \"Hi\")\n";
    let at = |at: &str| Diagnostic {
        code: "X".into(),
        severity: Severity::Error,
        at: Some(at.into()),
        line: None,
        message: String::new(),
        expected: None,
        actual: None,
        hint: None,
    };
    let mut typed = at("hero");
    typed.line = Some(1);
    let mut diags = [at("hero"), at("#overlays/title"), at("#camera"), at("her"), typed];
    locate(source, &mut diags);
    assert_eq!(diags.map(|d| d.line), [Some(2), Some(3), None, None, Some(1)]);
}
