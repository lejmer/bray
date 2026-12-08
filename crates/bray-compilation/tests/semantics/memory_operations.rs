use crate::test_support::{
    NULL_POINTER_SOURCE, compilation_with_options, compilation_with_target_operations, source_callable_body_key,
    source_function_body_key,
};
use bray_bound_tree::CheckedMemoryOperationKind;
use bray_diagnostics::{DiagnosticKind, DiagnosticRelatedLocationKind};
use bray_messages::DiagnosticRenderer;
use bray_testing::assert_goal_state_diagnostic_kind;

const ALLOCATION_SOURCE: &str = r#"trusted module app;

using core.memory;
trusted func main() uses(manual_alloc)
{
    let pointer = core.memory.allocate(bytes = 16, align = 4);
}
"#;

const DEVICE_VOLATILE_STORE_SOURCE: &str = r#"trusted module app;

using core.target;

trusted func main(pos pointer: DevicePointer<u8>, pos value: u8)
    uses(device_memory, intrinsic, raw_memory, unchecked_alias, unchecked_init)
{
    trusted core.target.device_volatile_store<u8>(pointer, value);
}
"#;

#[test]
fn compiler_known_callable_parameters_supply_default_templates() {
    let compilation = compilation_with_target_operations(ALLOCATION_SOURCE, true, true);

    let operations = match compilation.memory_operations(source_callable_body_key(&compilation)) {
        Ok(operations) => operations,
        Err(error) => panic!("allocation operation must publish: {error:?}"),
    };

    let [operation] = operations.value().operations() else {
        panic!("allocation call must publish one memory operation");
    };

    assert_eq!(operation.kind(), &CheckedMemoryOperationKind::RawAllocate);

    let flow = compilation
        .storage_flow(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("allocation storage flow must publish: {error:?}"));

    assert!(flow.diagnostics().is_empty(), "{:?}", flow.diagnostics());
}

#[test]
fn raw_memory_operations_are_rejected_without_target_raw_memory() {
    assert_unavailable_memory_operation(NULL_POINTER_SOURCE, false, true, "core.memory.null<i32>()");
}

#[test]
fn allocation_operations_are_rejected_without_target_allocation() {
    assert_unavailable_memory_operation(ALLOCATION_SOURCE, true, false, "core.memory.allocate(bytes = 16, align = 4)");
}

// Every native target profile lacks a device address space, so the baseline rejects device access.
#[test]
fn device_operations_are_rejected_without_a_target_device_address_space() {
    assert_unavailable_memory_operation(
        DEVICE_VOLATILE_STORE_SOURCE,
        true,
        true,
        "core.target.device_volatile_store<u8>(pointer, value)",
    );
}

/// Asserts that the checker rejects the one memory operation in `source` before code generation sees it.
fn assert_unavailable_memory_operation(source: &str, raw_memory: bool, allocation: bool, call: &str) {
    let compilation = compilation_with_target_operations(source, raw_memory, allocation);

    let operations = compilation
        .memory_operations(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("memory operations must publish: {error:?}"));

    assert!(operations.value().operations().is_empty());

    let unavailable = operations
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.kind() == DiagnosticKind::CheckingTargetMemoryOperationUnavailable)
        .collect::<Vec<_>>();

    let [diagnostic] = unavailable.as_slice() else {
        panic!(
            "the unavailable operation must publish one diagnostic: {:#?}",
            operations.diagnostics()
        );
    };

    // The span covers the whole call, including the namespace qualifier.
    assert!(
        span_text(source, diagnostic.primary_span()).ends_with(call),
        "{:?}",
        span_text(source, diagnostic.primary_span())
    );

    assert_goal_state_diagnostic_kind(
        operations.diagnostics(),
        DiagnosticKind::CheckingTargetMemoryOperationUnavailable,
    );
}

// Operands after the last input, such as outputs and labels, have no element in the inputs tuple.
#[test]
fn inline_assembly_operands_after_the_inputs_check_without_diagnostics() {
    let source = r#"trusted module app;

using core.target;

func alternate() -> never
{
    loop {}
}

trusted func main(pos pointer: DataPointer<u8>)
    uses(device_memory, intrinsic, raw_memory, unchecked_alias, unchecked_init)
{
    let branching: (i32,) = core.target.branching_assembly<(i32,), (i32,), (func() -> never,)>(
        template = "",
        constraints = "+reg,label",
        clobbers = "",
        features = "",
        options = 1,
        inputs = (42,),
        labels = (alternate,),
    );

    core.target.branching_assembly<(DataPointer<u8>,), unit, (func() -> never,)>(
        template = "",
        constraints = "m,label",
        clobbers = "",
        features = "",
        options = 0,
        inputs = (pointer,),
        labels = (alternate,),
    );
}
"#;

    let compilation = compilation_with_options(
        source,
        bray_compilation::CompilationOptions::new(
            bray_compilation::WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            bray_compilation::SelectedTarget::for_native(bray_target::NativeTarget::X86_64LinuxGnu),
        ),
    );

    let operations = compilation
        .memory_operations(source_function_body_key(&compilation, "main"))
        .unwrap_or_else(|error| panic!("inline assembly memory operations must publish: {error:?}"));

    assert!(operations.diagnostics().is_empty(), "{:#?}", operations.diagnostics());
    assert_eq!(operations.value().operations().len(), 2);
}

// A symbol operand records the instance the source names, including generic arguments that its callable type does
// not mention. A function of a generic type is reached through a member access, which is not a direct callable name.
#[test]
fn symbol_operands_record_the_instance_the_source_names() {
    let source = r#"trusted module app;

using core.target;

func marker<T>() -> usize
{
    return 0;
}

struct Holder<T>
{
    value: T;
}

impl Holder<T>
{
    static func halt() -> never
    {
        loop {}
    }
}

trusted func main()
    uses(device_memory, intrinsic, raw_memory, unchecked_alias, unchecked_init)
{
    let generic: (i32,) = core.target.assembly<(func() -> usize,), (i32,)>(
        template = "",
        constraints = "=reg,s",
        clobbers = "",
        features = "",
        options = 0,
        inputs = (marker<i32>,),
    );

    let member: (i32,) = core.target.assembly<(func() -> never,), (i32,)>(
        template = "",
        constraints = "=reg,s",
        clobbers = "",
        features = "",
        options = 0,
        inputs = (Holder<i32>.halt,),
    );
}
"#;

    let member = source.rfind("=reg,s").expect("the member call has a symbol constraint") + "=reg,".len();

    let compilation = compilation_with_options(
        source,
        bray_compilation::CompilationOptions::new(
            bray_compilation::WorkerBudget::serial(),
            bray_symbols::ProductKind::Library,
            bray_compilation::SelectedTarget::for_native(bray_target::NativeTarget::X86_64LinuxGnu),
        ),
    );

    let operations = compilation
        .memory_operations(source_function_body_key(&compilation, "main"))
        .unwrap_or_else(|error| panic!("symbol operand memory operations must publish: {error:?}"));

    let [diagnostic] = operations.diagnostics().iter().collect::<Vec<_>>()[..] else {
        panic!("only the member access must be rejected: {:#?}", operations.diagnostics());
    };

    let range = diagnostic.primary_span().expect("the diagnostic has a source span").range();

    assert_eq!(
        (
            diagnostic.kind(),
            DiagnosticRenderer::english().render(diagnostic).message().to_owned(),
            range.start().bytes() as usize,
        ),
        (
            DiagnosticKind::CheckingInvalidTargetControlContract,
            "the value for symbol constraint 's' is not a name".to_owned(),
            member,
        )
    );

    assert_eq!(operations.value().operations().len(), 1);
    assert!(!operations.value().is_recovered());
}

// Each program names a declaration that is broken, in a symbol, a label or an operand type. The body's own
// diagnostics report the broken part, and the memory pass neither crashes nor leaves a call unchecked silently. A
// constraint on a rejected trait is the one row that leaves the call unchecked, and the body reports why.
#[test]
fn target_control_calls_naming_broken_declarations_report_without_crashing() {
    let declarations = r#"func marker<T>() -> usize
    with(T: Missing)
{
    return 0;
}

func broken(pos value: Missing) -> never
{
    loop {}
}

struct Broken
{
    value: Missing;
}

type Alias = Missing;

trait Rejected
{
    func use_missing(pos value: Missing);
}

func guarded<T>() -> usize
    with(T: Rejected)
{
    return 0;
}
"#;

    // Each row also names whether the call is left unchecked and how many operations the body records.
    let rows = [
        (
            typed_operands("(func() -> usize,), (i32,)", "=reg,s", "(marker<i32>,)"),
            false,
            1,
        ),
        (
            typed_operands("(func() -> usize,), (i32,)", "=reg,s", "(guarded<i32>,)"),
            true,
            0,
        ),
        (
            typed_operands("(func(pos value: Missing) -> never,), (i32,)", "=reg,s", "(broken,)"),
            false,
            0,
        ),
        (
            label_row("(func(pos value: Missing) -> never,)", "(broken,)").replace("[[label]]", "label"),
            false,
            0,
        ),
        (
            typed_operands("(Broken,), (i32,)", "=reg,reg", "(Broken { value = 0 },)"),
            false,
            0,
        ),
        (typed_operands("(Alias,), (i32,)", "=reg,reg", "(number,)"), false, 0),
    ];

    for (statement, recovered, recorded) in rows {
        let source = format!("{TARGET_CONTROL_PRELUDE}{statement}\nreturn;\n}}\n\n{declarations}");

        let compilation = compilation_with_options(
            &source,
            bray_compilation::CompilationOptions::new(
                bray_compilation::WorkerBudget::serial(),
                bray_symbols::ProductKind::Library,
                bray_compilation::SelectedTarget::for_native(bray_target::NativeTarget::X86_64LinuxGnu),
            ),
        );

        let operations = compilation
            .memory_operations(source_function_body_key(&compilation, "main"))
            .unwrap_or_else(|error| panic!("memory operations must publish: {error:?}"));

        assert!(operations.diagnostics().has_errors(), "{statement}");
        assert_eq!(operations.value().is_recovered(), recovered, "{statement}");
        assert_eq!(operations.value().operations().len(), recorded, "{statement}");
    }
}

const TARGET_CONTROL_PRELUDE: &str = r#"trusted module app;

using core.target;

func alternate() -> never
{
    loop {}
}

func produce() -> i32
{
    return 0;
}

func diverge_with(pos value: i32) -> never
{
    loop {}
}

func pick() -> func() -> never
{
    return alternate;
}

async func wait_forever() -> never
{
    loop {}
}

trusted func main(
    pos pointer: DataPointer<u8>,
    pos number: i32,
    pos real: r32,
    pos text: string,
    pos order: MemoryOrder,
    pos bits: u32,
)
    uses(device_memory, intrinsic, raw_memory, unchecked_alias, unchecked_init)
{
"#;

/// Returns an assembly call statement whose arguments other than the named ones form a valid contract.
fn assembly(types: &str, template: &str, constraints: &str, clobbers: &str, features: &str, rest: &str) -> String {
    format!(
        "let ignored = core.target.assembly<{types}>(\n    template = \"{template}\",\n    constraints = \"{constraints}\",\n    clobbers = \"{clobbers}\",\n    features = \"{features}\",\n    {rest}\n);"
    )
}

/// An assembly call with one `i32` input and one `i32` output, varying only its constraints and inputs.
fn operands(constraints: &str, inputs: &str) -> String {
    assembly(
        "(i32,), (i32,)",
        "",
        constraints,
        "",
        "",
        &format!("options = 0,\n    inputs = {inputs},"),
    )
}

/// An assembly call with typed operands, varying only its constraints and inputs.
fn typed_operands(types: &str, constraints: &str, inputs: &str) -> String {
    assembly(types, "", constraints, "", "", &format!("options = 0,\n    inputs = {inputs},"))
}

/// An assembly call whose whole constraint literal is the marked range.
fn whole_constraints(constraints: &str) -> String {
    operands(constraints, "(number,)").replacen(&format!("\"{constraints}\""), &format!("[[\"{constraints}\"]]"), 1)
}

/// A valid assembly call except for the named literal part.
fn literal(template: &str, clobbers: &str, features: &str, options: &str) -> String {
    assembly(
        "(i32,), (i32,)",
        template,
        "=reg,reg",
        clobbers,
        features,
        &format!("options = {options},\n    inputs = (number,),"),
    )
}

/// Marks the whole call of an assembly statement as the expected range.
fn whole_call(statement: &str) -> String {
    statement
        .replacen("= core.target", "= [[core.target", 1)
        .replacen(");", ")]];", 1)
}

/// A valid assembly call whose `parameter` argument is the string variable `text`.
fn string_variable(parameter: &str) -> String {
    let valid = literal("", "", "", "0");

    let quoted = match parameter {
        "constraints" => "\"=reg,reg\"",
        _ => "\"\"",
    };

    valid.replacen(&format!("{parameter} = {quoted}"), &format!("{parameter} = [[text]]"), 1)
}

/// Compiles the prelude with `statement` in the body of `main`.
fn compile_main(target: bray_target::NativeTarget, statement: &str) -> bray_compilation::Compilation {
    let source = format!("{TARGET_CONTROL_PRELUDE}{statement}\nreturn;\n}}\n");

    let options = bray_compilation::CompilationOptions::new(
        bray_compilation::WorkerBudget::serial(),
        bray_symbols::ProductKind::Library,
        bray_compilation::SelectedTarget::for_native(target),
    );

    compilation_with_options(&source, options)
}

/// Each row breaks one target-control rule. `[[` and `]]` mark the exact source range the diagnostic must point at.
/// A nonempty last column is the exact rendered message, which checks the quoted text and counts.
#[test]
fn target_control_diagnostics_name_the_broken_rule_at_its_source() {
    use bray_target::NativeTarget::{Aarch64LinuxGnu, X86_64LinuxGnu};

    let too_many = format!("{}reg", "reg,".repeat(32));
    let too_long = "a".repeat(65_536);

    let rows = [
        (X86_64LinuxGnu, "let enabled = core.target.feature_enabled([[text]]);".to_owned(), DiagnosticKind::CheckingInvalidTargetControlContract, "not_literal", ""),
        (X86_64LinuxGnu, "core.target.compiler_fence([[MemoryOrder.Relaxed]]);".to_owned(), DiagnosticKind::CheckingInvalidTargetControlContract, "relaxed_fence", ""),
        (X86_64LinuxGnu, "core.target.hardware_fence([[order]]);".to_owned(), DiagnosticKind::CheckingInvalidTargetControlContract, "fence_order_not_written_in_place", ""),
        (X86_64LinuxGnu, string_variable("template"), DiagnosticKind::CheckingInvalidTargetControlContract, "not_literal", "the 'template' argument is not a compile-time literal"),
        (X86_64LinuxGnu, string_variable("constraints"), DiagnosticKind::CheckingInvalidTargetControlContract, "not_literal", "the 'constraints' argument is not a compile-time literal"),
        (X86_64LinuxGnu, string_variable("clobbers"), DiagnosticKind::CheckingInvalidTargetControlContract, "not_literal", "the 'clobbers' argument is not a compile-time literal"),
        (X86_64LinuxGnu, string_variable("features"), DiagnosticKind::CheckingInvalidTargetControlContract, "not_literal", "the 'features' argument is not a compile-time literal"),
        (X86_64LinuxGnu, literal("", "", "", "[[bits]]"), DiagnosticKind::CheckingInvalidTargetControlContract, "not_literal", "the 'options' argument is not a compile-time literal"),
        (X86_64LinuxGnu, literal("", "", "", "[[16]]"), DiagnosticKind::CheckingInvalidTargetControlContract, "unknown_option_bits", "the options set bits 0x10 outside the known option bits 0xf"),
        (X86_64LinuxGnu, literal("", "", "", "[[8]]"), DiagnosticKind::CheckingInvalidTargetControlContract, "unwind_option", ""),
        (
            X86_64LinuxGnu,
            "core.target.diverging_assembly<(i32,)>(\n    template = \"ud2\",\n    constraints = \"reg\",\n    clobbers = \"\",\n    features = \"\",\n    options = [[1]],\n    inputs = (number,),\n);".to_owned(),
            DiagnosticKind::CheckingInvalidTargetControlContract,
            "pure_diverging_assembly",
            "",
        ),
        (X86_64LinuxGnu, literal("", "[[memory]]", "", "1"), DiagnosticKind::CheckingInvalidTargetControlContract, "pure_memory_clobber", "pure assembly cannot clobber 'memory'"),
        (Aarch64LinuxGnu, literal("", "", "", "[[4]]"), DiagnosticKind::CheckingTargetControlUnsupported, "intel_dialect", "target 'aarch64-unknown-linux-gnu' does not provide the Intel assembly dialect"),
        (X86_64LinuxGnu, operands("=reg,[[]],reg", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "empty_list_entry", "the 'constraints' list has an empty entry"),
        (X86_64LinuxGnu, literal("", "rax,[[]]", "", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "empty_list_entry", "the 'clobbers' list has an empty entry"),
        (X86_64LinuxGnu, literal("", "", "\\u{73}se2,[[]]", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "empty_list_entry", "the 'features' list has an empty entry"),
        (X86_64LinuxGnu, whole_constraints(&too_many), DiagnosticKind::CheckingInvalidTargetControlContract, "too_many_operands", "the constraints declare 33 operands, more than the 32 allowed"),
        (X86_64LinuxGnu, whole_constraints(&too_long), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_list_too_long", "the constraint list is 65536 bytes long, more than the 65535 bytes allowed"),
        (X86_64LinuxGnu, operands("[[=]],reg", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_missing_class", "constraint '=' has no register class after its modifier"),
        (X86_64LinuxGnu, operands("=reg,[[&reg]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_modifier_in_class", ""),
        (X86_64LinuxGnu, operands("=reg,[[r\\0]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_nul", ""),
        (X86_64LinuxGnu, operands("=reg,[[{rax]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_unclosed_register", ""),
        (X86_64LinuxGnu, operands("=reg,[[rax}]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_unopened_register", ""),
        (X86_64LinuxGnu, operands("=reg,[[{}]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_empty_register", ""),
        (X86_64LinuxGnu, operands("=reg,[[{r{ax}]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_brace_in_class", ""),
        (X86_64LinuxGnu, operands("[[=m]],reg", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_reserved_class_output", ""),
        (X86_64LinuxGnu, typed_operands("i32, (i32,)", "=reg,reg", "[[number]]"), DiagnosticKind::CheckingInvalidTargetControlContract, "group_not_tuple", "the 'Inputs' type argument is not a tuple"),
        (X86_64LinuxGnu, whole_call(&typed_operands("(i32,), i32", "=reg,reg", "(number,)")), DiagnosticKind::CheckingInvalidTargetControlContract, "group_not_tuple", "the 'Outputs' type argument is not a tuple"),
        (
            X86_64LinuxGnu,
            "let ignored = core.target.branching_assembly<(i32,), (i32,), i32>(\n    template = \"\",\n    constraints = \"=reg,reg\",\n    clobbers = \"\",\n    features = \"\",\n    options = 0,\n    inputs = (number,),\n    labels = [[number]],\n);".to_owned(),
            DiagnosticKind::CheckingInvalidTargetControlContract,
            "group_not_tuple",
            "the 'Labels' type argument is not a tuple",
        ),
        (X86_64LinuxGnu, operands("=reg,reg,[[reg]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "constraint_without_element", "constraint 'reg' has no matching element in 'Inputs'"),
        (X86_64LinuxGnu, whole_constraints("=reg"), DiagnosticKind::CheckingInvalidTargetControlContract, "elements_without_constraint", "'Inputs' has 1 element but the constraints describe 0"),
        (X86_64LinuxGnu, typed_operands("(i32,), (u8,)", "[[+reg]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "in_out_type_mismatch", ""),
        (X86_64LinuxGnu, operands("reg,[[=reg]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "output_after_non_output", "output constraint '=reg' follows a constraint without an output"),
        (
            X86_64LinuxGnu,
            "let ignored = core.target.branching_assembly<(i32,), (i32,), (func() -> never,)>(\n    template = \"\",\n    constraints = \"label,[[=reg]],reg\",\n    clobbers = \"\",\n    features = \"\",\n    options = 0,\n    inputs = (number,),\n    labels = (alternate,),\n);".to_owned(),
            DiagnosticKind::CheckingInvalidTargetControlContract,
            "output_after_non_output",
            "",
        ),
        (
            X86_64LinuxGnu,
            format!("let values = (number,);\n{}", typed_operands("(i32,), (i32,)", "=reg,[[i]]", "values")),
            DiagnosticKind::CheckingInvalidTargetControlContract,
            "inputs_not_written_in_place",
            "constraint 'i' needs its value from a tuple written in place as the 'inputs' argument",
        ),
        (X86_64LinuxGnu, operands("=reg,[[i]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "immediate_not_literal", ""),
        (X86_64LinuxGnu, typed_operands("(r32,), (i32,)", "=reg,[[i]]", "(1.5,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "immediate_not_integer", ""),
        (X86_64LinuxGnu, typed_operands("(u128,), (i32,)", "=reg,[[i]]", "(18446744073709551616,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "immediate_too_large", ""),
        (X86_64LinuxGnu, typed_operands("(DataPointer<u8>,), (i32,)", "=reg,[[s]]", "(pointer,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "symbol_not_callable", ""),
        (
            X86_64LinuxGnu,
            typed_operands("(func() -> never,), (i32,)", "=reg,[[s]]", "(pick(),)"),
            DiagnosticKind::CheckingInvalidTargetControlContract,
            "symbol_not_name",
            "",
        ),
        (
            X86_64LinuxGnu,
            format!(
                "let callback: func() -> never = alternate;\n{}",
                typed_operands("(func() -> never,), (i32,)", "=reg,[[s]]", "(callback,)")
            ),
            DiagnosticKind::CheckingInvalidTargetControlContract,
            "symbol_not_declaration",
            "",
        ),
        (X86_64LinuxGnu, operands("=reg,[[m]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "memory_not_pointer", ""),
        (X86_64LinuxGnu, label_row("(i32,)", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "label_not_callable", ""),
        (X86_64LinuxGnu, label_row("(func(pos value: i32) -> never,)", "(diverge_with,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "label_has_parameters", ""),
        (X86_64LinuxGnu, label_row("(async func() -> never,)", "(wait_forever,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "label_not_synchronous", ""),
        (X86_64LinuxGnu, label_row("(func() -> i32,)", "(produce,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "label_returns", ""),
        (X86_64LinuxGnu, typed_operands("((i32, i32),), (i32,)", "=reg,[[reg]]", "((1, 2),)"), DiagnosticKind::CheckingInvalidTargetControlContract, "register_type_no_representation", ""),
        (X86_64LinuxGnu, typed_operands("(bool,), (i32,)", "=reg,[[reg]]", "(true,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "register_type_not_scalar", ""),
        (X86_64LinuxGnu, operands("=reg,[[xmm]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "register_integer_in_floating_class", ""),
        (X86_64LinuxGnu, typed_operands("(DataPointer<u8>,), (i32,)", "=reg,[[xmm]]", "(pointer,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "register_pointer_in_floating_class", ""),
        (X86_64LinuxGnu, typed_operands("(r32,), (i32,)", "=reg,[[reg]]", "(real,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "register_floating_in_integer_class", ""),
        (X86_64LinuxGnu, operands("=reg,[[reg_byte]]", "(number,)"), DiagnosticKind::CheckingInvalidTargetControlContract, "register_too_wide", "constraint 'reg_byte' places a 32-bit value in a register class of 8 bits"),
        (X86_64LinuxGnu, literal("nop[[\\0]]", "", "", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "template_nul", ""),
        (X86_64LinuxGnu, literal("mov [[$]]x", "", "", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "template_placeholder_number", "template placeholder '$' has no operand number"),
        (X86_64LinuxGnu, literal("mov [[${0]]", "", "", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "template_placeholder_unclosed", ""),
        (X86_64LinuxGnu, literal("mov [[$2]]", "", "", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "template_operand", "template placeholder '$2' names an operand beyond the 2 operand positions the constraints declare"),
        (X86_64LinuxGnu, literal("\u{e9}\\t [[$2]]", "", "", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "template_operand", "template placeholder '$2' names an operand beyond the 2 operand positions the constraints declare"),
        (X86_64LinuxGnu, literal("", "", "\\u{73}se2,[[sse/2]]", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "feature_name_character", "feature name 'sse/2' contains a character other than letters, digits, '_', '-' and '.'"),
        (X86_64LinuxGnu, literal("", "[[abi:]]", "", "0"), DiagnosticKind::CheckingInvalidTargetControlContract, "empty_clobber_abi", "clobber 'abi:' names no ABI after its 'abi:' prefix"),
        (X86_64LinuxGnu, operands("=reg,[[unknown]]", "(number,)"), DiagnosticKind::CheckingTargetControlUnsupported, "register_class", "target 'x86_64-unknown-linux-gnu' does not provide register class 'unknown'"),
        (X86_64LinuxGnu, operands("=reg,[[\\u{72}ax]]", "(number,)"), DiagnosticKind::CheckingTargetControlUnsupported, "register_class", ""),
        (X86_64LinuxGnu, operands("=reg,[[\\\\\u{e9}]]", "(number,)"), DiagnosticKind::CheckingTargetControlUnsupported, "register_class", ""),
        (X86_64LinuxGnu, operands("=reg,{[[x0]]}", "(number,)"), DiagnosticKind::CheckingTargetControlUnsupported, "physical_register", "target 'x86_64-unknown-linux-gnu' does not provide register 'x0'"),
        (X86_64LinuxGnu, operands("\\u{3d}{[[x0]]},reg", "(number,)"), DiagnosticKind::CheckingTargetControlUnsupported, "physical_register", "target 'x86_64-unknown-linux-gnu' does not provide register 'x0'"),
        (X86_64LinuxGnu, literal("", "[[x0]]", "", "0"), DiagnosticKind::CheckingTargetControlUnsupported, "clobber", "target 'x86_64-unknown-linux-gnu' does not provide clobber 'x0'"),
        (X86_64LinuxGnu, literal("", "\\u{61}bi:[[unknown]]", "", "0"), DiagnosticKind::CheckingTargetControlUnsupported, "clobber_abi", "target 'x86_64-unknown-linux-gnu' does not provide the caller-saved register set of ABI 'unknown'"),
        (X86_64LinuxGnu, literal("", "", "[[neon]]", "0"), DiagnosticKind::CheckingTargetControlUnsupported, "feature", "target 'x86_64-unknown-linux-gnu' does not provide target feature 'neon'"),
    ];

    let mut failures = Vec::new();

    for (target, statement, kind, key, message) in rows {
        let marked = format!("{TARGET_CONTROL_PRELUDE}{statement}\nreturn;\n}}\n");

        let start = marked
            .find("[[")
            .unwrap_or_else(|| panic!("row must mark its range: {statement}"));

        let end = marked
            .find("]]")
            .unwrap_or_else(|| panic!("row must mark its range: {statement}"))
            - "[[".len();

        let compilation = compile_main(target, &statement.replace("[[", "").replace("]]", ""));

        let operations = compilation
            .memory_operations(source_function_body_key(&compilation, "main"))
            .unwrap_or_else(|error| panic!("target-control memory operations must publish: {error:?}"));

        let target_control = operations
            .diagnostics()
            .iter()
            .filter(|diagnostic| is_target_control(diagnostic.kind()))
            .collect::<Vec<_>>();

        let [diagnostic] = target_control[..] else {
            failures.push(format!(
                "{statement}\nmust publish one diagnostic: {:#?}",
                operations.diagnostics()
            ));

            continue;
        };

        let reason = diagnostic.args().iter().find_map(|argument| match argument.value() {
            bray_diagnostics::DiagnosticArgValue::TargetControlProblem(problem) => Some(problem.as_str()),
            bray_diagnostics::DiagnosticArgValue::TargetControlRequirement(requirement) => Some(requirement.as_str()),
            _ => None,
        });

        let range = diagnostic.primary_span().expect("the diagnostic has a source span").range();
        let rendered = DiagnosticRenderer::english().render(diagnostic).message().to_owned();

        let actual = (
            diagnostic.kind(),
            reason,
            range.start().bytes() as usize,
            range.end().bytes() as usize,
        );

        if actual != (kind, Some(key), start, end) || (!message.is_empty() && rendered != message) {
            failures.push(format!(
                "{statement}\nexpected {:?} with {message:?}\nactual   {actual:?} with {rendered:?}",
                (kind, Some(key), start, end)
            ));

            continue;
        }

        assert_goal_state_diagnostic_kind(operations.diagnostics(), kind);
    }

    assert!(
        failures.is_empty(),
        "{} rows failed:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

fn is_target_control(kind: DiagnosticKind) -> bool {
    matches!(
        kind,
        DiagnosticKind::CheckingInvalidTargetControlContract | DiagnosticKind::CheckingTargetControlUnsupported
    )
}

/// A branching assembly call whose one label has the given type and value.
fn label_row(labels_type: &str, labels: &str) -> String {
    format!(
        "let ignored = core.target.branching_assembly<(i32,), (i32,), {labels_type}>(\n    template = \"\",\n    constraints = \"=reg,reg,[[label]]\",\n    clobbers = \"\",\n    features = \"\",\n    options = 0,\n    inputs = (number,),\n    labels = {labels},\n);"
    )
}

/// Each statement has a literal or element that an earlier pass rejects with its own diagnostic, so the memory pass
/// neither crashes nor adds a second diagnostic.
#[test]
fn target_control_calls_with_rejected_literals_add_no_diagnostic() {
    let statements = [
        literal("", "", "", "4294967296"),
        typed_operands("(u8,), (i32,)", "=reg,i", "(256,)"),
        literal("", "", "", "0").replacen("template = \"\"", "template = 5", 1),
        "let enabled = core.target.feature_enabled(5);".to_owned(),
    ];

    for statement in statements {
        let compilation = compile_main(bray_target::NativeTarget::X86_64LinuxGnu, &statement);

        let operations = compilation
            .memory_operations(source_function_body_key(&compilation, "main"))
            .unwrap_or_else(|error| panic!("memory operations must publish: {error:?}"));

        assert!(
            !operations
                .diagnostics()
                .iter()
                .any(|diagnostic| is_target_control(diagnostic.kind())),
            "{statement}\n{:#?}",
            operations.diagnostics()
        );

        assert!(operations.value().operations().is_empty(), "{statement}");
    }
}

#[test]
fn invalid_memory_obligations_publish_structured_semantic_diagnostics() {
    let cases = [
        (
            r#"trusted module app;

using core.memory;
trusted func main() -> u8 uses(raw_memory)
{
    let pointer = core.memory.null<u8>();
    return core.memory.read<u8>(pointer);
}
"#,
            DiagnosticKind::CheckingMissingTrustedMemoryGuarantees,
        ),
        (
            r#"trusted module app;

using core.memory;
trusted func main() -> u8 uses(raw_memory)
{
    let pointer = core.memory.null<u8>();
    return trusted core.memory.read<u8>(pointer);
}
"#,
            DiagnosticKind::CheckingUninitializedRawStorage,
        ),
        (
            r#"trusted module app;

using core.memory;
trusted func main() uses(manual_alloc, raw_memory, unchecked_init)
{
    let pointer = core.memory.allocate(bytes = 1, align = 1);

    trusted core.memory.deallocate(pointer = pointer, bytes = 1, align = 1);
    trusted core.memory.write<u8>(pointer, 1);
}
"#,
            DiagnosticKind::CheckingMemoryOperationAfterDeallocation,
        ),
        (
            r#"trusted module app;

using core.memory;
trusted func main() uses(manual_alloc, raw_memory, unchecked_init)
{
    let pointer = core.memory.allocate(bytes = 1, align = 1);

    trusted core.memory.write<u8>(pointer, 1);
    trusted core.memory.deallocate(pointer = pointer, bytes = 1, align = 1);
}
"#,
            DiagnosticKind::CheckingDeallocationWithOutstandingObligations,
        ),
    ];

    for (source, expected) in cases {
        let compilation = compilation_with_target_operations(source, true, true);

        let flow = compilation
            .storage_flow(source_callable_body_key(&compilation))
            .unwrap_or_else(|error| panic!("invalid memory storage flow must publish: {error:?}"));

        assert_goal_state_diagnostic_kind(flow.diagnostics(), expected);
    }
}

#[test]
fn invalidated_memory_reports_every_branch_deallocation_origin() {
    let source = r#"trusted module app;

using core.memory;
trusted func main(pos condition: bool) uses(manual_alloc, raw_memory, unchecked_init)
{
    let allocated = core.memory.allocate(bytes = 1, align = 1);
    let forwarded = allocated;
    let pointer = forwarded;
    if condition
    {
        trusted core.memory.deallocate(pointer = pointer, bytes = 1, align = 1);
    }
    else
    {
        trusted core.memory.deallocate(pointer = pointer, bytes = 1, align = 1);
    }
    trusted core.memory.write<u8>(pointer, 1);
}
"#;

    let compilation = compilation_with_target_operations(source, true, true);

    let flow = compilation
        .storage_flow(source_callable_body_key(&compilation))
        .unwrap_or_else(|error| panic!("branch memory flow must publish: {error:?}"));

    let diagnostic = flow
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingMemoryOperationAfterDeallocation)
        .next()
        .unwrap_or_else(|| panic!("post-branch write must report invalidated storage"));

    let origins = diagnostic
        .related_locations()
        .iter()
        .filter(|related| related.kind() == DiagnosticRelatedLocationKind::DeallocationOrigin)
        .collect::<Vec<_>>();

    let allocations = diagnostic
        .related_locations()
        .iter()
        .filter(|related| related.kind() == DiagnosticRelatedLocationKind::AllocationOrigin)
        .collect::<Vec<_>>();

    assert_eq!(origins.len(), 2, "{diagnostic:#?}");
    assert_eq!(allocations.len(), 1, "{diagnostic:#?}");
    assert_ne!(origins[0].span(), origins[1].span());

    // Each span covers the whole call, including the namespace qualifier.
    assert_eq!(
        span_text(source, diagnostic.primary_span()),
        "core.memory.write<u8>(pointer, 1)"
    );

    assert_eq!(
        span_text(source, Some(allocations[0].span())),
        "core.memory.allocate(bytes = 1, align = 1)"
    );

    for origin in origins {
        assert_eq!(
            span_text(source, Some(origin.span())),
            "core.memory.deallocate(pointer = pointer, bytes = 1, align = 1)"
        );
    }

    assert_goal_state_diagnostic_kind(flow.diagnostics(), DiagnosticKind::CheckingMemoryOperationAfterDeallocation);
}

#[test]
fn same_named_source_callables_are_not_memory_operations() {
    let compilation = compilation_with_target_operations(
        r#"
            module app;

            func main()
            {
                let value: i32 = allocate();
            }

            func allocate() -> i32
            {
                return 1;
            }
        "#,
        true,
        true,
    );

    let operations = match compilation.memory_operations(source_callable_body_key(&compilation)) {
        Ok(operations) => operations,
        Err(error) => panic!("source call memory operations must publish: {error:?}"),
    };

    assert!(operations.value().operations().is_empty());
    assert!(operations.diagnostics().is_empty());
}

#[test]
fn call_results_transfer_raw_state_only_from_checked_reference_inputs() {
    for (result, initialized) in [
        ("pointer", true),
        ("other", false),
        ("core.memory.null<u8>()", false),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            func forward(pos other: DataPointer<u8>, pos pointer: DataPointer<u8>) -> DataPointer<u8>
            {{
                return {result};
            }}
            trusted func main() -> u8 uses(manual_alloc, raw_memory, unchecked_init)
            {{
                let pointer = core.memory.allocate(bytes = 1, align = 1);
                trusted core.memory.write<u8>(pointer, 1);
                let returned = forward(core.memory.null<u8>(), pointer);
                return trusted core.memory.read<u8>(returned);
            }}
        "#
        );

        let compilation = compilation_with_target_operations(&source, true, true);

        let forwarding = compilation
            .storage_flow(crate::test_support::source_function_body_key(&compilation, "forward"))
            .expect("fixture callable must complete storage-flow analysis");

        assert!(
            forwarding.value().dependencies().effects().is_empty(),
            "forwarding performs no caller-storage mutation: {:?}",
            forwarding.value().dependencies().effects()
        );

        let flow = compilation
            .storage_flow(crate::test_support::source_function_body_key(&compilation, "main"))
            .unwrap_or_else(|error| panic!("returned pointer flow must publish: {error:?}"));

        assert_eq!(
            flow.diagnostics()
                .by_kind(DiagnosticKind::CheckingUninitializedRawStorage)
                .next()
                .is_none(),
            initialized,
            "result {result}: {:?}",
            flow.diagnostics()
        );

        let read = flow.value().memory_operations().last().expect("read decision must publish");

        assert_eq!(
            read.status(),
            if initialized {
                bray_bound_tree::MemoryOperationStatus::Valid
            } else {
                bray_bound_tree::MemoryOperationStatus::UninitializedRawStorage
            }
        );
    }
}

#[test]
fn checked_writes_preserve_unrelated_raw_initialization() {
    for target in ["left", "right"] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            struct Cell {{ mut value: u8; }}
            func rewrite(pos cell: &mut Cell) {{ cell.value = 2; }}
            trusted func main() -> u8 uses(raw_memory) {{
                let mut left: Cell = {{ value = 1 }};
                let mut right: Cell = {{ value = 1 }};
                let pointer = core.memory.address_of_mut(&mut left.value);
                rewrite(&mut {target});
                return trusted core.memory.read<u8>(pointer);
            }}
        "#
        );

        let compilation = compilation_with_target_operations(&source, true, true);
        let key = crate::test_support::source_function_body_key(&compilation, "main");

        let flow = compilation
            .storage_flow(key)
            .expect("fixture callable must complete storage-flow analysis");

        let status = flow
            .value()
            .memory_operations()
            .last()
            .expect("fixture sequence must contain its last item")
            .status();

        assert_eq!(
            status,
            bray_bound_tree::MemoryOperationStatus::Valid,
            "{target}: {:?}",
            flow.diagnostics()
        );
    }
}

#[test]
fn raw_memory_aliases_share_consumption_and_retirement() {
    use bray_bound_tree::MemoryOperationStatus;

    for (body, capabilities, expected) in [
        (
            r#"
            let pointer = core.memory.allocate(bytes = 1, align = 1);
            let alias = pointer;
            trusted core.memory.deallocate(pointer = alias, bytes = 1, align = 1);
            trusted core.memory.write<u8>(pointer, 1);
        "#,
            "manual_alloc, raw_memory, unchecked_init",
            MemoryOperationStatus::InvalidatedAllocation,
        ),
        (
            r#"
            let allocated = core.memory.allocate(bytes = 1, align = 1);
            let pointer = trusted core.memory.reinterpret<Payload, u8>(allocated);
            let alias = pointer;
            trusted core.memory.write<Payload>(pointer, { value = 1 });
            let first = trusted core.memory.read<Payload>(alias);
            let second = trusted core.memory.read<Payload>(pointer);
        "#,
            "manual_alloc, raw_memory, unchecked_init, layout_reinterpret",
            MemoryOperationStatus::UninitializedRawStorage,
        ),
        (
            r#"
            let mut pointer = core.memory.allocate(bytes = 1, align = 1);
            let alias = pointer;
            trusted core.memory.write<u8>(pointer, 1);
            pointer = core.memory.null<u8>();
            let value = trusted core.memory.read<u8>(alias);
        "#,
            "manual_alloc, raw_memory, unchecked_init",
            MemoryOperationStatus::Valid,
        ),
        (
            r#"
            let pointer = core.memory.allocate(bytes = 2, align = 1);
            let alias = core.memory.offset<u8>(pointer, elements = 1);
            trusted core.memory.deallocate(pointer = pointer, bytes = 2, align = 1);
            trusted core.memory.write<u8>(alias, 1);
        "#,
            "manual_alloc, raw_memory, unchecked_init",
            MemoryOperationStatus::InvalidatedAllocation,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            struct Payload {{ value: u8; }}
            trusted func main() uses({capabilities})
            {{
                {body}
            }}
        "#
        );

        let compilation = compilation_with_target_operations(&source, true, true);

        let flow = compilation
            .storage_flow(crate::test_support::source_function_body_key(&compilation, "main"))
            .expect("source alias flow must publish");

        let decision = flow
            .value()
            .memory_operations()
            .last()
            .expect("last memory operation must publish");

        assert_eq!(decision.status(), expected, "{body}: {:?}", flow.diagnostics());
    }
}

#[test]
fn empty_raw_copies_do_not_require_an_initialized_value() {
    for count in [0, 1] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            trusted func main()
                uses(raw_memory, unchecked_init)
            {{
                let pointer = core.memory.null<u8>();

                trusted core.memory.copy<u8>(pointer, destination = pointer, count = {count});
            }}
        "#
        );

        let compilation = compilation_with_target_operations(&source, true, true);

        let flow = crate::test_support::source_function_storage_flow(&compilation, "main");

        let copy = flow
            .value()
            .memory_operations()
            .last()
            .expect("copy publishes its memory decision");

        assert_eq!(
            copy.status(),
            if count == 0 {
                bray_bound_tree::MemoryOperationStatus::Valid
            } else {
                bray_bound_tree::MemoryOperationStatus::UninitializedRawStorage
            },
            "{:?}",
            flow.diagnostics()
        );
    }
}

#[test]
fn moving_raw_payloads_retires_initialization_evidence_for_every_alias() {
    for reinitialize in [false, true] {
        let replacement = if reinitialize {
            "trusted core.memory.write<Payload>(alias, { value = 2 });"
        } else {
            ""
        };

        let source = format!(
            r#"
            trusted module app;

            using core.memory;

            struct Payload
            {{
                value: u8;
            }}

            trusted func authorize(pos pointer: DataPointer<Payload>)
                ensures(
                    trusted core.memory.valid_read<Payload>(pointer = pointer, count = 1),
                    trusted core.memory.valid_write<Payload>(pointer = pointer, count = 1),
                    trusted core.memory.aligned_for<Payload>(pointer = pointer),
                )
                executes(pure, total)
            {{
            }}

            trusted func main()
                uses(manual_alloc, raw_memory, unchecked_init, layout_reinterpret)
            {{
                let allocated = core.memory.allocate(bytes = 1, align = 1);
                let pointer = trusted core.memory.reinterpret<Payload, u8>(allocated);
                let alias = pointer;

                trusted authorize(pointer);
                trusted core.memory.write<Payload>(pointer, {{ value = 1 }});

                let first = trusted core.memory.read<Payload>(alias);

                {replacement}

                let second = trusted core.memory.read<Payload>(pointer);
            }}
        "#
        );

        let compilation = compilation_with_target_operations(&source, true, true);

        let flow = crate::test_support::source_function_storage_flow(&compilation, "main");

        let operation = flow
            .value()
            .memory_operations()
            .last()
            .expect("second read publishes its decision");

        assert_eq!(
            operation.status(),
            if reinitialize {
                bray_bound_tree::MemoryOperationStatus::Valid
            } else {
                bray_bound_tree::MemoryOperationStatus::UninitializedRawStorage
            },
            "{:?}",
            flow.diagnostics()
        );

        if reinitialize {
            assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());
        } else {
            bray_testing::assert_goal_state_diagnostic_kind(
                flow.diagnostics(),
                DiagnosticKind::CheckingUninitializedRawStorage,
            );

            assert_eq!(flow.diagnostics().len(), 1, "{:?}", flow.diagnostics());
        }
    }
}

#[test]
fn conditional_raw_initialization_retains_the_possible_cleanup_obligation() {
    let source = r#"
        trusted module app;

        using core.memory;
        trusted func main(pos initialize: bool) uses(manual_alloc, raw_memory, unchecked_init)
        {
            let pointer = core.memory.allocate(bytes = 1, align = 1);
            if initialize
            {
                trusted core.memory.write<u8>(pointer, 1);
            }
            trusted core.memory.deallocate(pointer = pointer, bytes = 1, align = 1);
        }
    "#;

    let compilation = compilation_with_target_operations(source, true, true);

    let flow = compilation
        .storage_flow(source_callable_body_key(&compilation))
        .expect("conditional initialization flow must publish");

    assert_eq!(
        flow.value().memory_operations().last().expect("deallocation decision").status(),
        bray_bound_tree::MemoryOperationStatus::OutstandingObligations
    );

    let diagnostic = flow
        .diagnostics()
        .by_kind(DiagnosticKind::CheckingDeallocationWithOutstandingObligations)
        .next()
        .expect("possible value requires cleanup");

    assert!(
        diagnostic
            .related_locations()
            .iter()
            .any(|location| location.kind() == DiagnosticRelatedLocationKind::InitializationOrigin)
    );
}

#[test]
fn ordinary_ownership_observes_raw_target_transitions() {
    for (body, capabilities, moved) in [
        (
            r#"
            let mut payload: Payload = { value = 1 };
            let pointer = core.memory.address_of_mut(&mut payload);
            let first = trusted core.memory.read<Payload>(pointer);
            let byte = trusted core.memory.reinterpret<u8, Payload>(pointer);
            trusted core.memory.write<u8>(byte, 2);
            let second = payload;
        "#,
            "raw_memory, unchecked_init, layout_reinterpret",
            true,
        ),
        (
            r#"
            let mut payload: Payload = { value = 1 };
            let pointer = core.memory.address_of_mut(&mut payload);
            let alias = pointer;
            let first = trusted core.memory.read<Payload>(alias);
            let second = payload;
        "#,
            "raw_memory",
            true,
        ),
        (
            r#"
            let mut payload: Payload = { value = 1 };
            let pointer = core.memory.address_of_mut(&mut payload);
            let first = trusted core.memory.read<Payload>(pointer);
            trusted core.memory.write<Payload>(pointer, { value = 2 });
            let second = payload;
        "#,
            "raw_memory, unchecked_init",
            false,
        ),
        (
            r#"
            let mut pair: Pair = { left = { value = 1 }, right = { value = 2 } };
            let pointer = core.memory.address_of_mut(&mut pair.left);
            let first = trusted core.memory.read<Payload>(pointer);
            let second = pair.right;
        "#,
            "raw_memory",
            false,
        ),
        (
            r#"
            let mut pair: Pair = { left = { value = 1 }, right = { value = 2 } };
            let pointer = core.memory.address_of_mut(&mut pair.left);
            let first = trusted core.memory.read<Payload>(pointer);
            let second = pair.left;
        "#,
            "raw_memory",
            true,
        ),
    ] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            struct Payload {{ value: u8; }}
            struct Pair {{ mut left: Payload; mut right: Payload; }}
            trusted func main() uses({capabilities})
            {{
                {body}
            }}
        "#
        );

        let compilation = compilation_with_target_operations(&source, true, true);

        let flow = compilation
            .storage_flow(crate::test_support::source_function_body_key(&compilation, "main"))
            .expect("mixed ordinary and raw ownership flow must publish");

        if !moved {
            assert!(!flow.diagnostics().has_errors(), "{body}: {:?}", flow.diagnostics());
        }

        assert_eq!(
            flow.diagnostics()
                .by_kind(DiagnosticKind::CheckingUseOfMovedStorage)
                .next()
                .is_some(),
            moved,
            "{body}: {:?}",
            flow.diagnostics()
        );

        assert!(
            flow.value()
                .memory_operations()
                .iter()
                .all(|operation| operation.status() == bray_bound_tree::MemoryOperationStatus::Valid),
            "raw operations must succeed before checking later ownership: {:?}",
            flow.diagnostics()
        );
    }
}

#[test]
fn raw_moves_through_stored_borrows_reach_the_original_fields() {
    for (use_after_move, moved) in [("pair", true), ("pair.left", true), ("pair.right", false)] {
        let source = format!(
            r#"
            trusted module app;

            using core.memory;
            struct Payload {{ value: u8; }}
            struct Pair {{ mut left: Payload; mut right: Payload; }}
            trusted func main() uses(raw_memory)
            {{
                let mut pair: Pair = {{ left = {{ value = 1 }}, right = {{ value = 2 }} }};
                let alias = &mut pair;
                let pointer = core.memory.address_of_mut(&mut alias.left);
                let first = trusted core.memory.read<Payload>(pointer);
                let second = {use_after_move};
            }}
        "#
        );

        let compilation = compilation_with_target_operations(&source, true, true);

        let flow = compilation
            .storage_flow(crate::test_support::source_function_body_key(&compilation, "main"))
            .expect("derived physical field flow must publish");

        assert_eq!(
            flow.diagnostics()
                .by_kind(DiagnosticKind::CheckingUseOfMovedStorage)
                .next()
                .is_some(),
            moved,
            "{source}: {:?}",
            flow.diagnostics()
        );

        if !moved {
            assert!(!flow.diagnostics().has_errors(), "{source}: {:?}", flow.diagnostics());
        }

        if use_after_move == "pair" {
            let key = crate::test_support::source_function_body_key(&compilation, "main");

            let storage = compilation.storage_plan(key).expect("derived target plan");

            assert!(
                flow.value().operation_invalidations().any(|(_, effect)| {
                    matches!(effect, bray_bound_tree::StorageInvalidation::Observed { accesses, .. }
                    if accesses.values().flatten().any(|path| path.access_id(storage.value()).is_none()))
                }),
                "a raw alias must project its target into observations without requiring a source access"
            );
        }

        assert!(
            flow.value()
                .memory_operations()
                .iter()
                .all(|operation| operation.status() == bray_bound_tree::MemoryOperationStatus::Valid),
            "{:?}",
            flow.diagnostics()
        );
    }
}

#[test]
fn cleanup_without_external_mutation_preserves_raw_initialization() {
    let compilation = compilation_with_target_operations(
        r#"
        trusted module app;

        using core.memory;
        struct Guard { mut flag: bool; destruct() { self.flag = true; } }
        trusted func main() -> u8 uses(raw_memory) {
            let mut value: u8 = 1;
            let pointer = core.memory.address_of_mut(&mut value);
            { let guard: Guard = { flag = false }; }
            return trusted core.memory.read<u8>(pointer);
        }
    "#,
        true,
        true,
    );

    let flow = compilation
        .storage_flow(crate::test_support::source_function_body_key(&compilation, "main"))
        .expect("fixture callable must complete storage-flow analysis");

    assert!(!flow.diagnostics().has_errors(), "{:?}", flow.diagnostics());

    assert_eq!(
        flow.value()
            .memory_operations()
            .last()
            .expect("fixture sequence must contain its last item")
            .status(),
        bray_bound_tree::MemoryOperationStatus::Valid
    );
}

fn span_text(source: &str, span: Option<bray_source::SourceSpan>) -> &str {
    let range = span.expect("the diagnostic has a source span").range();
    let start = usize::try_from(range.start().bytes()).expect("test offsets fit in usize");
    let end = usize::try_from(range.end().bytes()).expect("test offsets fit in usize");

    &source[start..end]
}
