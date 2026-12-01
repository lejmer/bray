use crate::test_support::{
    compilation, source_callable_body_key, source_function_body_key,
    source_trait_callable_fulfillment_body_key,
};
use bray_bound_tree::{
    StorageAccessRoot, StorageBinding, StorageBindingTarget,
    StorageIdentity,
};

use bray_diagnostics::DiagnosticKind;
use bray_symbols::TypeData;

#[test]
fn storage_plans_retain_exact_branch_dependent_alternative_bindings() {
    let compilation = compilation(concat!(
        "module app;\n",
        "union Choice\n",
        "{\n",
        "    First(value: i32);\n",
        "    Second(value: i32);\n",
        "}\n",
        "func main(value: Choice)\n",
        "{\n",
        "    match value\n",
        "    {\n",
        "        case First(value = item) | Second(value = item)\n",
        "        {\n",
        "            item;\n",
        "        }\n",
        "    }\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let plan = match compilation.storage_plan(key) {
        Ok(plan) => plan,
        Err(error) => panic!("alternative-pattern storage planning must publish: {error:?}"),
    };

    let Some((_, StorageBinding::Identity(storage))) = plan
        .value()
        .bindings()
        .iter()
        .find(|(target, _)| matches!(target, StorageBindingTarget::Local(_)))
    else {
        panic!("coherent alternatives must retain one logical local binding");
    };

    let Some(StorageIdentity::Alternative { alternative, .. }) = plan.value().identity(*storage)
    else {
        panic!("coherent alternatives must retain an exact logical alias");
    };

    let Some(alternative) = plan.value().alternative(alternative) else {
        panic!("logical alias must retain its branch accesses");
    };

    assert_eq!(alternative.accesses().len(), 2);

    assert!(
        plan.value()
            .accesses()
            .iter()
            .all(|access| !access.is_recovered())
    );

    let Some((logical_access, _)) = plan.value().access_entries().find(
        |(_, access)| matches!(access.root(), StorageAccessRoot::Storage(root) if root == *storage),
    ) else {
        panic!("the matched region must access the logical alias");
    };

    assert_eq!(
        plan.value().relationship(logical_access, logical_access),
        bray_bound_tree::StorageRelationship::Identical
    );

    assert!(alternative.accesses().iter().all(|branch| {
        plan.value().relationship(logical_access, *branch)
            == bray_bound_tree::StorageRelationship::PotentiallyOverlapping
    }));
}

#[test]
fn recovered_pattern_projections_preserve_binding_diagnostics() {
    for (valid_source, occupied) in [
        (
            r#"module app;

struct Guard
{
    id: usize;
}

func guard() {}

func main(pos value: &box Guard) -> usize
{
    return match value
    {
        case box(fresh) { yield fresh.id; }
    };
}
"#,
            "guard",
        ),
        (
            r#"module app;

struct Guard
{
    id: usize;
}

func guard() {}

func main(pos value: &box Guard?) -> usize
{
    return match value
    {
        case box(?fresh) { yield fresh.id; }
        case _ { yield 0; }
    };
}
"#,
            "guard",
        ),
        (
            r#"module app;

struct Guard
{
    id: usize;
}

func guard() {}

func main(pos value: &(Guard?, Guard?)) -> usize
{
    return match value
    {
        case(?fresh, ?other) { yield other.id; }
        case _ { yield 0; }
    };
}
"#,
            "guard",
        ),
        (
            r#"module app;

struct Guard
{
    id: usize;
}

func main(pos value: &(Guard?, Guard?)) -> usize
{
    return match value
    {
        case(?first, ?fresh) { yield first.id; }
        case _ { yield 0; }
    };
}
"#,
            "first",
        ),
        (
            r#"module app;

struct Guard
{
    id: usize;
}

func main(pos value: &[Guard?; 2]) -> usize
{
    return match value
    {
        case [?first, ?fresh] { yield first.id; }
        case _ { yield 0; }
    };
}
"#,
            "first",
        ),
        (
            r#"module app;

struct Guard
{
    id: usize;
}

union Choice
{
    Pair(first: Guard, second: Guard);
    Empty;
}

func guard() {}

func main(pos value: &Choice) -> usize
{
    return match value
    {
        case Pair(first = fresh, second = other) { yield other.id; }
        case Empty { yield 0; }
    };
}
"#,
            "guard",
        ),
        (
            r#"module app;

struct Guard
{
    id: usize;
}

union Choice
{
    Pair(first: Guard, second: Guard);
    Empty;
}

func main(pos value: &Choice) -> usize
{
    return match value
    {
        case Pair(first = first, second = fresh) { yield first.id; }
        case Empty { yield 0; }
    };
}
"#,
            "first",
        ),
        (
            r#"module app;

struct Guard
{
    id: usize;
}

func guard() {}

func main(pos value: &(Guard?, Guard?)) -> usize
{
    if let (?fresh, ?other) = value
    {
        return other.id;
    }

    return 0;
}
"#,
            "guard",
        ),
    ] {
        let valid = compilation(valid_source);
        let diagnostics = valid.check_diagnostics();

        assert!(diagnostics.is_empty(), "{valid_source}: {diagnostics:?}");

        assert!(
            valid
                .lowered_unit(source_function_body_key(&valid, "main"))
                .expect("fixture callable must lower successfully")
                .value()
                .is_some()
        );

        let source = valid_source.replace("fresh", occupied);
        let compilation = compilation(&source);
        let key = source_function_body_key(&compilation, "main");

        let bound = compilation
            .bound_unit(key.clone())
            .expect("fixture callable must bind successfully");

        let expected = bound
            .diagnostics()
            .by_kind(DiagnosticKind::BindingNameAlreadyDefined)
            .collect::<Vec<_>>();

        assert_eq!(expected.len(), 1, "{source}: {:?}", bound.diagnostics());

        let span = expected[0]
            .primary_span()
            .expect("fixture `primary_span` call must succeed");

        assert_eq!(
            span.start().bytes(),
            u32::try_from(
                valid_source
                    .find("fresh")
                    .expect("fixture lookup must find its expected value")
            )
            .expect("fixture value must fit the requested representation")
        );

        assert_eq!(
            span.range()
                .slice_str(&source)
                .expect("fixture `slice_str` call must succeed"),
            occupied
        );

        assert!(!expected[0].related_locations().is_empty());

        let diagnostics = compilation.check_diagnostics();

        let actual = diagnostics
            .by_kind(DiagnosticKind::BindingNameAlreadyDefined)
            .collect::<Vec<_>>();

        assert_eq!(actual, expected, "{source}: {diagnostics:?}");

        assert!(
            compilation
                .lowered_unit(key)
                .expect("fixture callable must lower successfully")
                .value()
                .is_none()
        );
    }
}

#[test]
fn nullable_projection_refinements_are_established_by_body_analysis() {
    let compilation = compilation(
        r#"module app;

struct Guard
{
    id: usize;
}

func main(pos value: &Guard?) -> usize
{
    return match value
    {
        case ?guard { yield guard.id; }
        case none { yield 0; }
    };
}
"#,
    );

    assert!(compilation.check_diagnostics().is_empty());

    let key = source_function_body_key(&compilation, "main");

    let refinements = compilation
        .refinements(key.clone())
        .expect("fixture callable must have checked refinements");

    let flow = compilation
        .storage_flow(key)
        .expect("fixture callable must complete storage-flow analysis");

    assert!(!refinements.value().is_recovered());
    assert!(!refinements.value().occurrences().is_empty());
    assert!(!flow.value().is_recovered());
}

#[test]
fn storage_plans_retain_recovery_without_panicking() {
    let compilation = compilation(concat!(
        "module app;\n",
        "func main(value: i32)\n",
        "{\n",
        "    let broken: i32 = ;\n",
        "    value;\n",
        "}\n",
    ));

    let key = source_callable_body_key(&compilation);

    let control = match compilation.control_flow(key.clone()) {
        Ok(control) => control,
        Err(error) => panic!("recovered control flow must publish: {error:?}"),
    };

    assert!(control.value().is_recovered());

    let plan = match compilation.storage_plan(key.clone()) {
        Ok(plan) => plan,
        Err(error) => panic!("recovered storage planning must publish: {error:?}"),
    };

    assert!(
        plan.value()
            .accesses()
            .iter()
            .any(bray_bound_tree::StorageAccess::is_recovered)
    );

    let liveness = match compilation.liveness(key) {
        Ok(liveness) => liveness,
        Err(error) => panic!("recovered liveness analysis must publish: {error:?}"),
    };

    assert!(liveness.value().is_recovered());
}

#[test]
fn implementation_self_parameter_storage_uses_the_checked_body_type() {
    for borrow in ["&", "&mut "] {
        let source = format!(
            "module app; struct Holder {{ value: i32; }} trait Forward {{ static func forward(pos value: {borrow}Self) -> {borrow}Self; }} impl Holder(Forward) {{ static func forward(pos value: {borrow}Self) -> {borrow}Self {{ return value; }} }}"
        );

        let compilation = compilation(&source);

        assert!(!compilation.check_diagnostics().has_errors(), "{source}");

        let key = source_trait_callable_fulfillment_body_key(&compilation, "forward");

        let plan = compilation
            .storage_plan(key.clone())
            .expect("fixture callable must have a storage plan");

        let values = compilation
            .semantic_value_store()
            .expect("fixture compilation must provide its semantic value store");

        let mut parameters = 0;

        for (identity, storage) in plan.value().identity_entries() {
            if !matches!(storage, bray_bound_tree::StorageIdentity::Parameter(_)) {
                continue;
            }

            parameters += 1;

            let ty = plan
                .value()
                .storage_type(identity)
                .expect("fixture `storage_type` call must succeed");

            let data = values.type_data(ty);

            let TypeData::Borrow { target, .. } = data else {
                panic!("parameter must remain borrowed: {data:?}");
            };

            assert!(matches!(
                values.type_data(*target),
                TypeData::Named { .. }
            ));

            let lowered = compilation
                .lowered_unit(key.clone())
                .expect("fixture callable must lower successfully");

            let mir = lowered
                .value()
                .as_ref()
                .expect("fixture optional value must be present")
                .mir()
                .expect("fixture instance must retain its MIR");

            assert_eq!(
                mir.storages()
                    .iter()
                    .find(|storage| matches!(storage.kind(), bray_ir::MirStorageKind::Parameter(0)))
                    .expect("fixture lookup must find its expected value")
                    .ty(),
                ty
            );
        }

        assert_eq!(parameters, 1);
    }
}
