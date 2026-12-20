use bray_diagnostics::DiagnosticKind;

use crate::support::fixtures::source_errors;

const SHAPES: &str = r#"
    module app;

    trait Shape
    {
        func area() -> r64;
    }

    trait PureShape = Shape
    {
        func area() -> r64
            executes(pure, total);
    }

    struct Square
    {
        side: r64;
    }

    impl Square(Shape)
    {
        func area() -> r64
            executes(pure, total)
        {
            return self.side * self.side;
        }
    }

    struct Blob
    {
        size: r64;
    }

    impl Blob(Shape)
    {
        func area() -> r64
        {
            return self.size;
        }
    }

    func total_area<S>(pos shapes: &[S]) -> r64
        with(S: PureShape)
        executes(pure, total)
    {
        let mut sum: r64 = 0.0;
        let mut index: usize = 0;

        while index < shapes.length()
        {
            sum += shapes[index].area();
            index += 1;
        }

        return sum;
    }
"#;

#[test]
fn a_type_meets_a_refinement_when_its_declarations_promise_enough() {
    let source = format!(
        r#"{SHAPES}
        func squares(pos shapes: &[Square]) -> r64 {{ return total_area(shapes); }}
        func blobs(pos blobs: &[Blob]) -> r64 {{ return total_area(blobs); }}
    "#
    );

    let errors = source_errors(&source);

    assert!(
        errors.contains(&(DiagnosticKind::CheckingNoApplicableCandidate, "total_area(blobs)".to_owned()))
            && errors.iter().all(|(_, text)| text.starts_with("total_area")),
        "{errors:#?}"
    );
}
