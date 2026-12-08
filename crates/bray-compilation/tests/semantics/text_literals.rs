use bray_compilation::{Compilation, CompilationRequest};
use bray_source::{SourceIdentity, SourceInput, SourceVersion};
use bray_symbols::PackageIdentity;

fn compilation(source: &str) -> Compilation {
    let source = SourceInput::virtual_text(SourceIdentity::new(1), "text-literals", SourceVersion::new(1), source);

    let request = CompilationRequest::new(
        PackageIdentity::try_new("text.literal.test").expect("test package identity is valid"),
        vec![source],
    );

    Compilation::load(request).expect("text literal source loads")
}

#[test]
fn text_literals_reject_escapes_that_do_not_form_utf8() {
    // Byte escapes and surrogate scalars are the inputs closest to text that is not UTF-8.
    for literal in [r#""\x80""#, r#"'\x41'"#, r#"'\u{D800}'"#, r#""\u{DFFF}""#] {
        let compilation = compilation(&format!("module app;\n\nconst value = {literal};\n"));

        let diagnostics = compilation.check_diagnostics();

        assert!(diagnostics.has_errors(), "{literal} must be rejected: {diagnostics:?}");
    }
}
