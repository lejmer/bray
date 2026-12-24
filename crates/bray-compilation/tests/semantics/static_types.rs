use crate::test_support::{CLEANUP_TAKEOVER_SOURCE, compilation};
use bray_diagnostics::{DiagnosticKind, DiagnosticNoteKind, SeverityKind};

/// Returns each error of a source, with the hints that it gives.
fn errors(body: &str) -> Vec<(DiagnosticKind, Vec<DiagnosticNoteKind>)> {
    let source = format!("module app;\nusing core.memory;\n{body}\n");

    compilation(&source)
        .check_diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity() == SeverityKind::Error)
        .map(|diagnostic| (diagnostic.kind(), diagnostic.notes().iter().map(|note| note.kind()).collect()))
        .collect()
}

fn unmet(note: DiagnosticNoteKind) -> (DiagnosticKind, Vec<DiagnosticNoteKind>) {
    (DiagnosticKind::CheckingTypeConditionNotSatisfied, vec![note])
}

#[test]
fn a_static_has_a_type_whose_values_can_end_anywhere() {
    let unended = unmet(DiagnosticNoteKind::EndStaticAnywhere);

    for directive in ["", "@thread_local "] {
        assert_eq!(
            errors(&format!("{directive}static Pending: Task<u32>? = none;")),
            std::slice::from_ref(&unended),
            "{directive}"
        );
    }

    assert_eq!(
        errors("@thread_local static Empty<T>: T? = none;"),
        std::slice::from_ref(&unended)
    );

    assert_eq!(
        errors("@thread_local static Empty<T>: T?\n    with(disposable<T>()) = none;"),
        []
    );
}

#[test]
fn threads_can_share_the_type_of_a_product_static() {
    let unshared = unmet(DiagnosticNoteKind::ShareProductStatic);

    assert_eq!(
        errors("static Pointer: DataPointer<u8>? = none;"),
        std::slice::from_ref(&unshared)
    );

    // Each thread has its own thread-local static.
    assert_eq!(errors("@thread_local static Pointer: DataPointer<u8>? = none;"), []);

    assert_eq!(
        errors("static Empty<T>: T?\n    with(disposable<T>()) = none;"),
        std::slice::from_ref(&unshared)
    );

    assert_eq!(
        errors("static Empty<T>: T?\n    with(disposable<T>(), transferable<T>()) = none;"),
        []
    );
}

#[test]
fn what_a_guarded_part_of_a_static_holds_is_self_contained() {
    let borrowing = unmet(DiagnosticNoteKind::GuardSelfContainedContent);

    assert_eq!(
        errors("static Lock: core.memory.Guarded<(&u32)?> = core.memory.guarded<(&u32)?>(none);"),
        std::slice::from_ref(&borrowing)
    );

    assert_eq!(
        errors(
            "struct Pair { value: core.memory.Guarded<(&u32)?>; }\n\
             @thread_local static Lock: Pair = Pair { value = core.memory.guarded<(&u32)?>(none) };"
        ),
        std::slice::from_ref(&borrowing)
    );

    assert_eq!(
        errors("static Lock: core.memory.Guarded<u32> = core.memory.guarded<u32>(0);"),
        []
    );
}

#[test]
fn a_borrow_of_a_thread_local_static_stays_in_the_body_that_makes_it() {
    let escaping = (
        DiagnosticKind::CheckingEscapingStorageDependency,
        vec![DiagnosticNoteKind::EscapingStorageDependencyResolution],
    );

    for body in [
        "func get() -> &u32 { return &Cache; }",
        "func id<T>(pos value: T) -> T { return value; }\nfunc get() -> &u32 { return id(&Cache); }",
        "struct Holder { value: &u32; }\nfunc get() -> Holder { return Holder { value = &Cache }; }",
    ] {
        assert_eq!(
            errors(&format!("@thread_local static Cache: u32 = 0;\n{body}")),
            std::slice::from_ref(&escaping),
            "{body}"
        );

        // A product static stays while the product is loaded.
        assert_eq!(errors(&format!("static Cache: u32 = 0;\n{body}")), [], "{body}");
    }

    assert_eq!(
        errors("@thread_local static Cache: u32 = 0;\nfunc get() -> u32 { let value = &Cache; return value.*; }"),
        []
    );
}

#[test]
fn a_thread_local_static_can_keep_a_borrow_of_another_one_on_the_same_thread() {
    let outliving = (
        DiagnosticKind::CheckingStaticDependencyOutlivesOwner,
        vec![DiagnosticNoteKind::MarkStaticThreadLocal],
    );

    let source = |directive: &str| {
        format!(
            "struct Holder {{ value: &u32; }}\n@thread_local static Cache: u32 = 0;\n\
             {directive}static Current: Holder = Holder {{ value = &Cache }};"
        )
    };

    assert_eq!(errors(&source("@thread_local ")), []);

    // A product static outlives the thread.
    assert_eq!(errors(&source("")), std::slice::from_ref(&outliving));

    let escaping = (
        DiagnosticKind::CheckingEscapingStorageDependency,
        vec![DiagnosticNoteKind::EscapingStorageDependencyResolution],
    );

    for body in [
        "return Current.value;",
        "return &Current.value.*;",
        "let holder = &Current; return holder.value;",
    ] {
        let get = format!("func get() -> &u32 {{ {body} }}");

        // The borrow stays on the thread also when it comes out of the static that keeps it.
        assert_eq!(
            errors(&format!("{}\n{get}", source("@thread_local "))),
            std::slice::from_ref(&escaping),
            "{body}"
        );

        // What the static keeps lives as long as the product.
        assert_eq!(
            errors(&format!(
                "{}\n{get}",
                source("@thread_local ").replacen("@thread_local ", "", 1)
            )),
            [],
            "{body}"
        );
    }
}

#[test]
fn a_thread_local_static_holds_no_value_that_only_exists_on_the_main_thread() {
    let window = "struct Window\n    requires(main_thread_execution())\n{\n    id: u32;\n}\n";

    let main_thread_only = (
        DiagnosticKind::CheckingThreadLocalStaticMainThreadType,
        vec![DiagnosticNoteKind::KeepMainThreadStateOwned],
    );

    for declaration in [
        "@thread_local static Current: Window? = none;",
        "struct Screen { window: Window?; }\n@thread_local static Current: Screen = Screen { window = none };",
    ] {
        assert_eq!(
            errors(&format!("{window}{declaration}")),
            std::slice::from_ref(&main_thread_only),
            "{declaration}"
        );
    }

    assert_eq!(errors("@thread_local static Current: u32? = none;"), []);

    let source = format!("module app;\nusing core.memory;\n{window}@thread_local static Current: Window? = none;\n");

    bray_testing::assert_goal_state_diagnostic_kind(
        compilation(&source).check_diagnostics(),
        DiagnosticKind::CheckingThreadLocalStaticMainThreadType,
    );
}

/// Whether a type counts doesn't depend on how many other types a value has as parts.
#[test]
fn a_thread_local_static_holds_no_main_thread_value_among_many_parts() {
    let parts = (0..300)
        .map(|index| format!("struct Part{index} {{ value: u32; }}\n"))
        .collect::<String>();

    let fields = (0..300)
        .map(|index| format!("    part{index}: Part{index}?;\n"))
        .collect::<String>();

    let values = (0..300).map(|index| format!("part{index} = none, ")).collect::<String>();

    let source = format!(
        "struct Window\n    requires(main_thread_execution())\n{{\n    id: u32;\n}}\n{parts}struct Screen\n{{\n{fields}    \
         window: Window?;\n}}\n@thread_local static Current: Screen = Screen {{ {values}window = none }};"
    );

    assert_eq!(
        errors(&source),
        [(
            DiagnosticKind::CheckingThreadLocalStaticMainThreadType,
            vec![DiagnosticNoteKind::KeepMainThreadStateOwned],
        )]
    );
}

#[test]
fn a_static_of_an_endless_type_reports_only_the_type() {
    let reported =
        errors("struct Node<T> { next: (box Node<(T,)>)?; }\nstatic Root: Node<i32> = Node<i32> { next = none };");

    assert_eq!(
        reported,
        [(
            DiagnosticKind::CheckingGrowingType,
            vec![DiagnosticNoteKind::ContainSameOrSmallerTypes],
        )]
    );
}

#[test]
fn a_static_without_an_initializer_reports_only_the_missing_initializer() {
    for declaration in [
        "static Pending: u32;",
        "@thread_local static Pending: u32;",
        "static Pending: u32 = ;",
    ] {
        let reported = errors(declaration);

        assert_eq!(reported.len(), 1, "{declaration}: {reported:?}");
        assert_eq!(reported[0].0, DiagnosticKind::SyntaxExpectedToken, "{declaration}");
    }
}

#[test]
fn a_static_can_start_its_initializer_with_a_trust_boundary() {
    let source = format!(
        "trusted module app;\nusing core.memory;\n{CLEANUP_TAKEOVER_SOURCE}\nstatic Stored: Uninit<u32> = kept<u32>(3);\n"
    );

    bray_testing::assert_goal_state_diagnostic_outcome(compilation(&source).check_diagnostics(), None, &source);
}
