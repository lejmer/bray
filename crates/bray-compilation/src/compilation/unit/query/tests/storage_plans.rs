use crate::test_support::{compilation, source_callable_body_key};
use bray_bound_tree::{
    BoundUnitKind, StorageAccessPurpose, StorageAccessRoot, StorageBindingTarget,
    StorageIdentity, StorageProjection,
};

use std::sync::Arc;

#[test]
fn storage_plans_publish_unit_local_identities_accesses_and_dependencies() {
    let compilation = compilation(concat!(
        "module app;\n",
        "struct Point\n",
        "{\n",
        "    x: i32;\n",
        "    y: i32;\n",
        "}\n",
        "func main(input: Point, items: [i32; 4]) -> i32\n",
        "{\n",
        "    let mut value: i32 = input.x;\n",
        "    let { x, y }: Point = input;\n",
        "    let shared = &value;\n",
        "    let exclusive = & mut value;\n",
        "    let first = items[0];\n",
        "    let middle = items[1..3];\n",
        "    value = x;\n",
        "    return value;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    assert_eq!(
        compilation.state.storage_plans.is_published(&key),
        Ok(false)
    );

    let first = match compilation.storage_plan(key.clone()) {
        Ok(plan) => plan,
        Err(error) => panic!("storage planning must publish: {error:?}"),
    };

    assert!(
        first
            .value()
            .identities()
            .iter()
            .any(|identity| { matches!(identity, StorageIdentity::Parameter(_)) })
    );

    assert!(
        first
            .value()
            .identities()
            .iter()
            .any(|identity| { matches!(identity, StorageIdentity::LocalOwned(_)) })
    );

    assert!(
        first
            .value()
            .identities()
            .iter()
            .any(|identity| { matches!(identity, StorageIdentity::Result(_)) })
    );

    assert!(
        first
            .value()
            .identities()
            .iter()
            .any(|identity| { matches!(identity, StorageIdentity::Temporary(_)) })
    );

    assert!(
        first
            .value()
            .bindings()
            .iter()
            .any(|(target, _)| { matches!(target, StorageBindingTarget::Parameter(_)) })
    );

    assert!(
        first
            .value()
            .bindings()
            .iter()
            .any(|(target, _)| { matches!(target, StorageBindingTarget::Local(_)) })
    );

    assert!(
        first
            .value()
            .bindings()
            .iter()
            .any(|(target, _)| { matches!(target, StorageBindingTarget::Result) })
    );

    assert!(first.value().accesses().iter().any(|access| {
        access
            .projections()
            .iter()
            .any(|projection| matches!(projection, StorageProjection::ProductField(_)))
    }));

    assert!(!first.value().borrow_capabilities().is_empty());

    assert!(
        first
            .value()
            .accesses()
            .iter()
            .any(|access| { matches!(access.root(), StorageAccessRoot::Borrow(_)) })
    );

    for purpose in [
        StorageAccessPurpose::Read,
        StorageAccessPurpose::Initialize,
        StorageAccessPurpose::Write,
        StorageAccessPurpose::ValueTransfer,
        StorageAccessPurpose::Assignment,
        StorageAccessPurpose::Member,
        StorageAccessPurpose::Index,
        StorageAccessPurpose::Slice,
        StorageAccessPurpose::Projection,
        StorageAccessPurpose::Borrow(bray_symbols::BorrowKind::Shared),
        StorageAccessPurpose::Borrow(bray_symbols::BorrowKind::Mutable),
    ] {
        assert!(
            first
                .value()
                .access_plans()
                .iter()
                .any(|plan| plan.purpose() == purpose),
            "storage plan must retain {purpose:?}"
        );
    }

    let second = match compilation.storage_plan(key.clone()) {
        Ok(plan) => plan,
        Err(error) => panic!("repeated storage planning must publish: {error:?}"),
    };

    assert!(Arc::ptr_eq(&first, &second));

    let dependencies = match compilation
        .state
        .fact_runtime
        .dependencies(&crate::fact::CompilationFactKey::StoragePlan(key.clone()))
    {
        Ok(Some(dependencies)) => dependencies,
        Ok(None) => panic!("published storage plans must retain dependencies"),
        Err(error) => panic!("storage-plan dependencies must be readable: {error:?}"),
    };

    assert!(dependencies.contains(&crate::fact::CompilationFactKey::BoundUnit(key.clone())));

    assert!(
        dependencies.contains(&crate::fact::CompilationFactKey::ExpressionSemantics(
            key.clone()
        ))
    );

    assert!(
        dependencies.contains(&crate::fact::CompilationFactKey::CheckedPatterns(
            key.clone()
        ))
    );
}

#[test]
fn storage_plans_cover_receiver_predicate_and_anonymous_parameters() {
    let compilation = compilation(concat!(
        "module app;\n",
        "predicate accepts(value: i32) = true;\n",
        "struct Counter\n",
        "{\n",
        "    func read() -> i32\n",
        "    {\n",
        "        return 0;\n",
        "    }\n",
        "}\n",
        "func main()\n",
        "{\n",
        "    let callable = lambda(value: i32)\n",
        "    {\n",
        "        value;\n",
        "    };\n",
        "}\n",
    ));

    let keys = match compilation.declared_unit_keys_for_test() {
        Ok(keys) => keys,
        Err(error) => panic!("declared unit keys must be available: {error:?}"),
    };

    let receiver = keys
        .iter()
        .filter(|key| key.kind() == BoundUnitKind::CallableBody)
        .filter_map(|key| compilation.storage_plan(key.clone()).ok())
        .find(|plan| {
            plan.value()
                .identities()
                .iter()
                .any(|identity| matches!(identity, StorageIdentity::Receiver(_)))
        })
        .unwrap_or_else(|| panic!("type callable storage must retain its receiver"));

    assert!(receiver.diagnostics().is_empty());

    let predicate_key = keys
        .iter()
        .find(|key| key.kind() == BoundUnitKind::PredicateDefinition)
        .unwrap_or_else(|| panic!("predicate definition key must be available"));

    let predicate = match compilation.storage_plan(predicate_key.clone()) {
        Ok(plan) => plan,
        Err(error) => panic!("predicate storage planning must publish: {error:?}"),
    };

    assert!(
        predicate
            .value()
            .identities()
            .iter()
            .any(|identity| matches!(identity, StorageIdentity::PredicateParameter(_)))
    );

    let main = source_callable_body_key(&compilation);

    let bound = match compilation.bound_unit(main) {
        Ok(bound) => bound,
        Err(error) => panic!("source callable must bind: {error:?}"),
    };

    let [nested] = bound.value().nested_units() else {
        panic!("source callable must contain one anonymous callable");
    };

    let anonymous = match compilation.storage_plan(nested.clone()) {
        Ok(plan) => plan,
        Err(error) => panic!("anonymous callable storage planning must publish: {error:?}"),
    };

    assert!(
        anonymous
            .value()
            .identities()
            .iter()
            .any(|identity| matches!(identity, StorageIdentity::AnonymousParameter(_)))
    );
}
