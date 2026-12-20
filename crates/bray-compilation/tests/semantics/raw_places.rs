use crate::call_requirements::unproven_calls;
use crate::test_support::compilation;

const HEADER: &str = "trusted module app;\nusing core.memory;\n";

fn diagnostics(body: &str) -> Vec<String> {
    let source = format!("{HEADER}{body}");

    compilation(&source)
        .check_diagnostics()
        .iter()
        .map(|diagnostic| format!("{:?} {:?}: {}", diagnostic.kind(), diagnostic.primary_span().map(|span| (span.range().start().bytes(), &source[span.range().start().bytes() as usize..span.range().end().bytes() as usize])), bray_messages::DiagnosticRenderer::english().render(diagnostic).message()))
        .collect()
}

#[test]
fn probe_reading_a_raw_place() {
    let found = diagnostics(
        "trusted func get(pos pointer: DataPointer<u32>) -> u32
    requires(
        trusted core.memory.valid_read(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
        trusted core.memory.initialized_as<u32>(pointer = pointer),
    )
    uses(raw_memory)
{
    return trusted pointer.*;
}

trusted func unproven(pos pointer: DataPointer<u32>) -> u32
    uses(raw_memory)
{
    return trusted pointer.*;
}
",
    );

    panic!("{found:#?}");
}

#[test]
fn probe_borrowing_and_assigning_a_raw_place() {
    let _ = unproven_calls;

    let found = diagnostics(
        "trusted func set(pos pointer: DataPointer<u32>)
    requires(
        trusted core.memory.valid_write(pointer = pointer, count = 1),
        trusted core.memory.aligned_for<u32>(pointer = pointer),
        trusted core.memory.initialized_as<u32>(pointer = pointer),
    )
    uses(raw_memory)
{
    trusted pointer.* = 3;
}

trusted func set_unproven(pos pointer: DataPointer<u32>)
    uses(raw_memory)
{
    trusted pointer.* = 3;
}

trusted func look(pos pointer: DataPointer<u32>) -> u32
    uses(raw_memory, unchecked_alias)
{
    let value: &u32 = trusted &pointer.*;

    return value.*;
}
",
    );

    panic!("{found:#?}");
}
