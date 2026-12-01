use crate::test_support::{
    compilation_with_target_operations, only_call_selection, source_callable_body_key,
};
use bray_bound_tree::{CheckedMemoryOperationKind, SemanticSelection};
use bray_compiler_known::ImplementationHook;
use std::sync::Arc;

#[test]
fn memory_operations_publish_lazily_from_compiler_known_hooks() {
    let source = r#"module app;

using core.memory;
func main()
{
    let pointer = core.memory.null<i32>();
}
"#;

    let compilation = compilation_with_target_operations(source, true, false);

    let key = source_callable_body_key(&compilation);

    assert_eq!(
        compilation.state.memory_operations.is_published(&key),
        Ok(false)
    );

    let selections = match compilation.semantic_selections(key.clone()) {
        Ok(selections) => selections,
        Err(error) => panic!("semantic selections must publish: {error:?}"),
    };

    let selection = only_call_selection(selections.value());

    let SemanticSelection::Call(call) = selection.selection() else {
        panic!("null pointer call must select a call");
    };

    let Some(definition) = call.target().declaration() else {
        panic!("null pointer call must select a declaration");
    };

    assert_eq!(
        compilation
            .available_compiler_known_symbols()
            .symbol_implementation(definition.symbol()),
        Some(ImplementationHook::RawPointerNull)
    );

    let first = match compilation.memory_operations(key.clone()) {
        Ok(operations) => operations,
        Err(error) => panic!("memory operations must publish: {error:?}"),
    };

    assert!(
        first.diagnostics().is_empty(),
        "memory operation checking must be diagnostic-free: {:?}",
        first.diagnostics()
    );

    let [operation] = first.value().operations() else {
        panic!("null pointer call must publish one memory operation");
    };

    assert!(matches!(
        operation.kind(),
        CheckedMemoryOperationKind::Null { .. }
    ));

    let repeated = match compilation.memory_operations(key) {
        Ok(operations) => operations,
        Err(error) => panic!("repeated memory operations must publish: {error:?}"),
    };

    assert!(Arc::ptr_eq(&first, &repeated));

    let flow = match compilation.storage_flow(source_callable_body_key(&compilation)) {
        Ok(flow) => flow,
        Err(error) => panic!("storage flow must publish: {error:?}"),
    };

    let [decision] = flow.value().memory_operations() else {
        panic!("storage flow must retain the null operation decision");
    };

    assert_eq!(
        decision.status(),
        bray_bound_tree::MemoryOperationStatus::Valid
    );
}
