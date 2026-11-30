use bray_compilation::{Compilation, FactQueryError};
use bray_diagnostics::DiagnosticBag;
use bray_lowering::LoweredUnit;
use serde::Serialize;

use crate::inspection::lowered::model::{
    InspectionMirOperation, InspectionMirSource, InspectionMirTerminator, InspectionMirUnit,
    MirInspectionModelError,
};
use crate::inspection::lowered::notation;
use crate::inspection::unit::{UnitInspectionSelectionError, select_units};
use crate::inspection::{
    InspectionOutput, InspectionSources, InspectionSyntaxAnchor, TreeWriter, push_text_diagnostic,
    render_pretty_json,
};
use crate::output::{DiagnosticJson, diagnostic_jsons};
use crate::{InspectionTarget, OutputFormat};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LoweredInspectionRenderError {
    Evaluation(FactQueryError),
    Json(String),
    Model(MirInspectionModelError),
    Source,
    SourceIndexOverflow(bray_source::TextSizeOverflow),
}

impl From<bray_source::TextSizeOverflow> for LoweredInspectionRenderError {
    fn from(error: bray_source::TextSizeOverflow) -> Self {
        Self::SourceIndexOverflow(error)
    }
}

impl From<MirInspectionModelError> for LoweredInspectionRenderError {
    fn from(error: MirInspectionModelError) -> Self {
        Self::Model(error)
    }
}

impl From<UnitInspectionSelectionError> for LoweredInspectionRenderError {
    fn from(error: UnitInspectionSelectionError) -> Self {
        match error {
            UnitInspectionSelectionError::Evaluation(error) => Self::Evaluation(error),
            UnitInspectionSelectionError::Source => Self::Source,
            UnitInspectionSelectionError::SourceOverflow(error) => Self::SourceIndexOverflow(error),
        }
    }
}

pub(crate) fn render_lowered_inspection(
    compilation: &Compilation,
    target: InspectionTarget,
    output_format: OutputFormat,
) -> Result<InspectionOutput, LoweredInspectionRenderError> {
    let (units, diagnostics) = inspect_units(compilation, target)?;

    let report = LoweredInspectionReport::new(target, units, &diagnostics, compilation);

    let stdout = match output_format {
        OutputFormat::Text => render_text_report(&report),
        OutputFormat::Json => render_pretty_json(&report)
            .map_err(|error| LoweredInspectionRenderError::Json(error.to_string()))?,
    };

    Ok(InspectionOutput::new(stdout, diagnostics))
}

pub(crate) fn render_mir_inspection(
    compilation: &Compilation,
    target: InspectionTarget,
    output_format: OutputFormat,
    include_source: bool,
) -> Result<InspectionOutput, LoweredInspectionRenderError> {
    let (units, diagnostics) = inspect_units(compilation, target)?;

    let notations = units
        .iter()
        .map(|unit| InspectionMirNotation::from_unit(unit, include_source))
        .collect::<Vec<_>>();

    let stdout = match output_format {
        OutputFormat::Text => render_notation_text(&notations, &diagnostics, compilation),
        OutputFormat::Json => {
            let report = MirNotationReport {
                kind: "mir_inspection",
                source_id: target.source_id(),
                offset: target.position().map(u32::from),
                units: notations,
                has_errors: diagnostics.has_errors(),
                diagnostics: diagnostic_jsons(&diagnostics, Some(compilation.sources())),
            };

            render_pretty_json(&report)
                .map_err(|error| LoweredInspectionRenderError::Json(error.to_string()))?
        }
    };

    Ok(InspectionOutput::new(stdout, diagnostics))
}

fn inspect_units(
    compilation: &Compilation,
    target: InspectionTarget,
) -> Result<(Vec<InspectionLoweredUnit>, DiagnosticBag), LoweredInspectionRenderError> {
    let selection = select_units(compilation, target)?;

    let (source_diagnostics, bounds) = selection.into_parts();

    if bounds.is_empty() {
        return Ok((Vec::new(), source_diagnostics));
    }

    let symbols = compilation
        .symbol_graph()
        .map_err(LoweredInspectionRenderError::Evaluation)?;

    let semantic_values = compilation
        .semantic_value_store()
        .map_err(LoweredInspectionRenderError::Evaluation)?;

    let sources = InspectionSources::new(compilation.sources())?;
    let mut diagnostics = source_diagnostics;
    let mut units = Vec::with_capacity(bounds.len());

    for bound in bounds {
        // The lowering state owns its unit key independently of the selected bound state.
        let key = bound.value().key().clone();

        let lowered = compilation
            .lowered_unit(key)
            .map_err(LoweredInspectionRenderError::Evaluation)?;

        diagnostics =
            DiagnosticBag::merged_all([&diagnostics, bound.diagnostics(), lowered.diagnostics()]);

        let source =
            InspectionSyntaxAnchor::from_anchor(&sources, bound.value().key().source().syntax());

        let unit_kind = bound.value().key().kind().as_str();

        let unit = match lowered.value() {
            Some(LoweredUnit::Mir(mir)) => InspectionLoweredUnit::Mir {
                mir: Box::new(InspectionMirUnit::from_mir(
                    mir,
                    symbols,
                    semantic_values,
                    &sources,
                )?),
            },
            Some(LoweredUnit::CompileTime(_)) => {
                InspectionLoweredUnit::CompileTime { unit_kind, source }
            }
            None => InspectionLoweredUnit::Unavailable { unit_kind, source },
        };

        units.push(unit);
    }

    Ok((units, diagnostics))
}

#[derive(Serialize)]
struct LoweredInspectionReport {
    kind: &'static str,
    source_id: u32,
    offset: Option<u32>,
    units: Vec<InspectionLoweredUnit>,
    has_errors: bool,
    diagnostics: Vec<DiagnosticJson>,
}

impl LoweredInspectionReport {
    fn new(
        target: InspectionTarget,
        units: Vec<InspectionLoweredUnit>,
        diagnostics: &DiagnosticBag,
        compilation: &Compilation,
    ) -> Self {
        Self {
            kind: "lowered_inspection",
            source_id: target.source_id(),
            offset: target.position().map(u32::from),
            units,
            has_errors: diagnostics.has_errors(),
            diagnostics: diagnostic_jsons(diagnostics, Some(compilation.sources())),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "representation", rename_all = "snake_case")]
enum InspectionLoweredUnit {
    Mir {
        mir: Box<InspectionMirUnit>,
    },
    CompileTime {
        unit_kind: &'static str,
        source: InspectionSyntaxAnchor,
    },
    Unavailable {
        unit_kind: &'static str,
        source: InspectionSyntaxAnchor,
    },
}

#[derive(Serialize)]
struct MirNotationReport {
    kind: &'static str,
    source_id: u32,
    offset: Option<u32>,
    units: Vec<InspectionMirNotation>,
    has_errors: bool,
    diagnostics: Vec<DiagnosticJson>,
}

#[derive(Serialize)]
struct InspectionMirNotation {
    unit_kind: &'static str,
    unit_id: Option<u32>,
    representation: &'static str,
    notation: Option<String>,
}

impl InspectionMirNotation {
    fn from_unit(unit: &InspectionLoweredUnit, include_source: bool) -> Self {
        match unit {
            InspectionLoweredUnit::Mir { mir } => Self {
                unit_kind: mir.unit_kind,
                unit_id: Some(mir.unit_id),
                representation: "mir",
                notation: Some(notation::render_unit(mir, include_source)),
            },
            InspectionLoweredUnit::CompileTime { unit_kind, .. } => Self {
                unit_kind,
                unit_id: None,
                representation: "compile_time",
                notation: None,
            },
            InspectionLoweredUnit::Unavailable { unit_kind, .. } => Self {
                unit_kind,
                unit_id: None,
                representation: "unavailable",
                notation: None,
            },
        }
    }
}

fn render_text_report(report: &LoweredInspectionReport) -> String {
    let mut output = match report.offset {
        Some(offset) => format!(
            "Lowered units at source {} offset {offset}\n",
            report.source_id
        ),
        None => format!("Lowered units for source {}\n", report.source_id),
    };

    if report.units.is_empty() {
        output.push_str("No independently lowered units were selected.\n");
    }

    for (index, unit) in report.units.iter().enumerate() {
        if index > 0 {
            output.push('\n');
        }

        push_text_unit(&mut output, unit);
    }

    if !report.diagnostics.is_empty() {
        output.push_str("\nDiagnostics:\n");

        for diagnostic in &report.diagnostics {
            push_text_diagnostic(&mut output, diagnostic);
        }
    }

    output
}

fn push_text_unit(output: &mut String, unit: &InspectionLoweredUnit) {
    match unit {
        InspectionLoweredUnit::Mir { mir } => push_text_mir(output, mir),
        InspectionLoweredUnit::CompileTime { unit_kind, source } => {
            output.push_str(&format!(
                "Unit {unit_kind} [compile-time] {}\n",
                source.location_text()
            ));
        }
        InspectionLoweredUnit::Unavailable { unit_kind, source } => {
            output.push_str(&format!(
                "Unit {unit_kind} [unavailable] {}\n",
                source.location_text()
            ));
        }
    }
}

fn push_text_mir(output: &mut String, mir: &InspectionMirUnit) {
    output.push_str(&format!(
        "Unit {} [unit:{}] target={} abi={}\n",
        mir.unit_kind, mir.unit_id, mir.target, mir.runtime_abi
    ));

    let mut writer = TreeWriter::new("  ");
    let has_frame = mir.frame.is_some();

    writer.push_line(false, &format!("Source {}", source_text(&mir.source)));
    writer.push_line(false, &format!("Entry block:{}", mir.entry));

    writer.push_line(false, &format!("Storage ({})", mir.storages.len()));
    writer.enter_children(false);

    for (index, storage) in mir.storages.iter().enumerate() {
        writer.push_line(
            index + 1 == mir.storages.len(),
            &format!(
                "{} storage:{} {}",
                storage.storage_kind,
                storage.id,
                storage.r#type.text()
            ),
        );
    }

    writer.leave_children();

    writer.push_line(false, &format!("Values ({})", mir.values.len()));
    writer.enter_children(false);

    for (index, value) in mir.values.iter().enumerate() {
        writer.push_line(
            index + 1 == mir.values.len(),
            &format!(
                "value:{} {} <- {}:{}",
                value.id,
                value.r#type.text(),
                value.origin.kind,
                value.origin.id
            ),
        );
    }

    writer.leave_children();

    writer.push_line(!has_frame, &format!("Blocks ({})", mir.blocks.len()));
    writer.enter_children(!has_frame);

    for (index, block) in mir.blocks.iter().enumerate() {
        let block_is_last = index + 1 == mir.blocks.len();

        writer.push_line(
            block_is_last,
            &format!("{} block:{}", block.block_kind, block.id),
        );

        writer.enter_children(block_is_last);

        for operation in &block.operations {
            push_text_operation(&mut writer, operation, false);
        }

        push_text_terminator(&mut writer, &block.terminator);
        writer.leave_children();
    }

    writer.leave_children();

    if let Some(frame) = &mir.frame {
        writer.push_line(true, &format!("Frame {} abi={}", frame.id, frame.abi));
        writer.enter_children(true);

        for (index, state) in frame.states.iter().enumerate() {
            writer.push_line(
                index + 1 == frame.states.len(),
                &format!(
                    "state:{} -> block:{} broadcast:block:{}",
                    state.id, state.entry, state.broadcast
                ),
            );
        }

        writer.leave_children();
    }

    output.push_str(&writer.into_string());
}

fn push_text_operation(writer: &mut TreeWriter, operation: &InspectionMirOperation, is_last: bool) {
    let result = operation
        .result
        .map(|value| format!(" -> value:{value}"))
        .unwrap_or_default();

    writer.push_line(
        is_last,
        &format!(
            "{} operation:{}{result}",
            operation.operation_kind, operation.id
        ),
    );

    writer.enter_children(is_last);

    let detail_count = operation.attributes.len()
        + operation.operands.len()
        + operation.places.len()
        + operation.symbols.len()
        + operation.types.len()
        + operation.semantic_values.len();

    let mut detail_index = 0;

    for attribute in &operation.attributes {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}={}", attribute.name, attribute.value.text()),
        );
    }

    for operand in &operation.operands {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}={}", operand.role, operand_text(&operand.operand)),
        );
    }

    for place in &operation.places {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}=storage:{}", place.role, place.place.storage),
        );
    }

    for symbol in &operation.symbols {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}={}", symbol.role, symbol.symbol.text()),
        );
    }

    for r#type in &operation.types {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}={}", r#type.role, r#type.r#type.text()),
        );
    }

    for semantic_value in &operation.semantic_values {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &semantic_value_text(semantic_value),
        );
    }

    writer.leave_children();
}

fn push_text_terminator(writer: &mut TreeWriter, terminator: &InspectionMirTerminator) {
    writer.push_line(true, &format!("{} terminator", terminator.terminator_kind));

    let detail_count = terminator.attributes.len()
        + terminator.operands.len()
        + terminator.places.len()
        + terminator.symbols.len()
        + terminator.types.len()
        + terminator.semantic_values.len()
        + terminator.edges.len();

    if detail_count == 0 {
        return;
    }

    writer.enter_children(true);

    let mut detail_index = 0;

    for attribute in &terminator.attributes {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}={}", attribute.name, attribute.value.text()),
        );
    }

    for operand in &terminator.operands {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}={}", operand.role, operand_text(&operand.operand)),
        );
    }

    for place in &terminator.places {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}=storage:{}", place.role, place.place.storage),
        );
    }

    for symbol in &terminator.symbols {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}={}", symbol.role, symbol.symbol.text()),
        );
    }

    for r#type in &terminator.types {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &format!("{}={}", r#type.role, r#type.r#type.text()),
        );
    }

    for semantic_value in &terminator.semantic_values {
        detail_index += 1;

        writer.push_line(
            detail_index == detail_count,
            &semantic_value_text(semantic_value),
        );
    }

    for edge in &terminator.edges {
        detail_index += 1;

        let cleanup = edge
            .cleanup_phase
            .map(|phase| format!(" [{phase}]"))
            .unwrap_or_default();

        let arguments = edge
            .arguments
            .iter()
            .map(operand_text)
            .collect::<Vec<_>>()
            .join(", ");

        writer.push_line(
            detail_index == detail_count,
            &format!(
                "{} -> block:{}({arguments}){cleanup}",
                edge.role, edge.target
            ),
        );
    }

    writer.leave_children();
}

fn semantic_value_text(value: &super::model::InspectionMirSemanticValue) -> String {
    let text = value
        .text
        .as_ref()
        .map(|text| format!(" {text}"))
        .unwrap_or_default();

    format!("{}={}:{}{}", value.role, value.value_kind, value.id, text)
}

fn render_notation_text(
    units: &[InspectionMirNotation],
    diagnostics: &DiagnosticBag,
    compilation: &Compilation,
) -> String {
    let mut output = String::new();

    for (index, unit) in units.iter().enumerate() {
        if index > 0 {
            output.push('\n');
        }

        match &unit.notation {
            Some(notation) => output.push_str(notation),
            None => output.push_str(&format!(
                "// {} unit has {} representation\n",
                unit.unit_kind, unit.representation
            )),
        }
    }

    let diagnostics = diagnostic_jsons(diagnostics, Some(compilation.sources()));

    if !diagnostics.is_empty() {
        output.push_str("\nDiagnostics:\n");

        for diagnostic in &diagnostics {
            push_text_diagnostic(&mut output, diagnostic);
        }
    }

    output
}

fn source_text(source: &InspectionMirSource) -> String {
    match source {
        InspectionMirSource::Source { syntax, synthesis } => {
            let synthesis = synthesis
                .as_ref()
                .map(|synthesis| format!(" synthesized {}:{}", synthesis.role, synthesis.ordinal))
                .unwrap_or_default();

            format!("{}{}", syntax.location_text(), synthesis)
        }
        InspectionMirSource::ExecutableHost { package, product } => {
            format!("generated {package}/{product}")
        }
        InspectionMirSource::CompilerProvidedCallable { .. }
        | InspectionMirSource::GeneratedLifecycle { .. }
        | InspectionMirSource::ImportedExecutable { .. }
        | InspectionMirSource::ImportedSource { .. } => super::notation::source_text(source),
    }
}

fn operand_text(operand: &super::model::InspectionMirOperand) -> String {
    use super::model::InspectionMirOperand;

    match operand {
        InspectionMirOperand::Value { value } => format!("value:{value}"),
        InspectionMirOperand::Constant { value, r#type } => {
            format!("constant {value}: {}", r#type.text())
        }
        InspectionMirOperand::ConstantTerm { term, r#type } => {
            format!("constant term {term}: {}", r#type.text())
        }
        InspectionMirOperand::Immediate { value, r#type } => {
            format!("immediate {value}: {}", r#type.text())
        }
        InspectionMirOperand::Copy { place } => format!("copy storage:{}", place.storage),
        InspectionMirOperand::Move { place } => format!("move storage:{}", place.storage),
    }
}

#[cfg(test)]
mod tests {
    use bray_bound_tree::BoundUnitKind;
    use bray_compilation::Compilation;
    use bray_ir::MirUnitId;
    use bray_lowering::{ExecutableHostLoweringInput, lower_executable_host};
    use bray_source::{SourceIdentity, SourceInput, SourceVersion};
    use bray_symbols::PackageIdentity;
    use bray_testing::{test_executable_host_contract, test_mir_target};
    use serde_json::Value;

    use super::{InspectionMirUnit, render_lowered_inspection, render_mir_inspection};
    use crate::inspection::InspectionSources;
    use crate::{InspectionTarget, OutputFormat};

    const SOURCE: &str = concat!(
        "module app;\n",
        "\n",
        "func main() -> i32\n",
        "{\n",
        "    let value: i32 = 1;\n",
        "\n",
        "    return value;\n",
        "}\n",
    );

    #[test]
    fn lowered_inspection_exposes_typed_cross_references() {
        let compilation = compilation(SOURCE);

        let output = render_lowered_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Json,
        )
        .unwrap_or_else(|error| panic!("lowered inspection should render: {error:?}"));

        let (json, diagnostics) = output.into_parts();

        let value: Value = serde_json::from_str(&json)
            .unwrap_or_else(|error| panic!("lowered inspection JSON must parse: {error}"));

        assert_eq!(value["kind"], "lowered_inspection");
        assert_eq!(value["units"][0]["representation"], "mir");
        assert!(value["units"][0]["mir"]["blocks"].is_array());
        assert!(value["units"][0]["mir"]["values"].is_array());
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn structural_text_uses_final_connector_for_block_terminators() {
        let compilation = compilation(SOURCE);

        let output = render_lowered_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Text,
        )
        .unwrap_or_else(|error| panic!("lowered inspection should render: {error:?}"));

        let (text, diagnostics) = output.into_parts();

        assert!(
            text.lines()
                .any(|line| { line.trim_start() == "└─ return terminator" })
        );

        assert!(
            !text
                .lines()
                .any(|line| { line.trim_start() == "├─ return terminator" })
        );

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn mir_notation_is_deterministic_and_code_like() {
        let compilation = compilation(SOURCE);
        let target = InspectionTarget::source(0);

        let first = render_mir_inspection(&compilation, target, OutputFormat::Text, true)
            .unwrap_or_else(|error| panic!("MIR notation should render: {error:?}"));

        let second = render_mir_inspection(&compilation, target, OutputFormat::Text, true)
            .unwrap_or_else(|error| panic!("MIR notation should remain available: {error:?}"));

        let (first, first_diagnostics) = first.into_parts();

        let (second, second_diagnostics) = second.into_parts();

        assert_eq!(first, second);

        assert_eq!(
            first,
            concat!(
                "mir synchronous unit45 {\n",
                "    target = \"x86_64-unknown-linux-gnu\";\n",
                "    runtime_abi = 1.0;\n",
                "    // source: function_declaration test.bray 2:1..8:1 @12..78\n",
                "\n",
                "    local slot0: i32;\n",
                "\n",
                "    bb0 entry: // source: function_declaration test.bray 2:1..8:1 @12..78\n",
                "        init slot0 <- 1: i32; // source: irrefutable_pattern test.bray 5:9..5:13 @42..47\n",
                "        return copy slot0; // source: return_expression test.bray 6:1..7:16 @58..75\n",
                "}\n",
            )
        );

        assert!(first.contains("mir synchronous unit"));
        assert!(first.contains("bb0 entry:"));
        assert!(first.contains("init slot0 <- 1: i32;"));
        assert!(first.contains("return"));
        assert!(!first.contains("operator="));
        assert!(!first.contains("operand="));
        assert!(first_diagnostics.is_empty(), "{first_diagnostics:?}");
        assert!(second_diagnostics.is_empty(), "{second_diagnostics:?}");
    }

    #[test]
    fn mir_notation_omits_source_annotations_by_default() {
        let compilation = compilation(SOURCE);

        let output = render_mir_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Text,
            false,
        )
        .unwrap_or_else(|error| {
            panic!("MIR notation should render without source comments: {error:?}")
        });

        let (text, diagnostics) = output.into_parts();

        assert!(text.contains("mir synchronous unit"));
        assert!(text.contains("bb0 entry:"));
        assert!(!text.contains("// source:"));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn mir_json_wraps_notation_without_flattening_the_structural_report() {
        let compilation = compilation(SOURCE);

        let output = render_mir_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Json,
            true,
        )
        .unwrap_or_else(|error| panic!("MIR JSON should render: {error:?}"));

        let (json, diagnostics) = output.into_parts();

        let value: Value = serde_json::from_str(&json)
            .unwrap_or_else(|error| panic!("MIR JSON must parse: {error}"));

        assert_eq!(value["kind"], "mir_inspection");

        assert!(
            value["units"][0]["notation"]
                .as_str()
                .is_some_and(|notation| notation.contains("mir synchronous unit"))
        );

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn mir_notation_keeps_async_control_flow_explicit() {
        let source = concat!(
            "module app;\n",
            "\n",
            "async func main() -> i32\n",
            "{\n",
            "    let pending = child();\n",
            "    let value: i32 = await pending;\n",
            "\n",
            "    return value;\n",
            "}\n",
            "\n",
            "async func child() -> i32\n",
            "{\n",
            "    return 1;\n",
            "}\n",
        );

        let compilation = compilation(source);

        let output = render_mir_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Text,
            true,
        )
        .unwrap_or_else(|error| panic!("async MIR notation should render: {error:?}"));

        let (text, diagnostics) = output.into_parts();

        assert!(text.contains("frame"));
        assert!(text.contains("async create_frame"));
        assert!(text.contains("suspend"));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn mir_notation_keeps_branch_and_range_edges_explicit() {
        let source = concat!(
            "module app;\n",
            "\n",
            "func main() -> i32\n",
            "{\n",
            "    let mut total: i32 = 0;\n",
            "\n",
            "    for value in 0..4\n",
            "    {\n",
            "        total += value;\n",
            "    }\n",
            "\n",
            "    if total > 0\n",
            "    {\n",
            "        return total;\n",
            "    }\n",
            "\n",
            "    return total;\n",
            "}\n",
        );

        let compilation = compilation(source);

        let output = render_mir_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Text,
            true,
        )
        .unwrap_or_else(|error| panic!("control-flow MIR notation should render: {error:?}"));

        let (text, diagnostics) = output.into_parts();

        assert!(text.contains("iterate range"));
        assert!(text.contains("branch"));
        assert!(text.contains("-> bb"));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn recovered_lowering_outcomes_remain_inspectable() {
        let source = concat!(
            "module app;\n",
            "\n",
            "func main() -> i32\n",
            "{\n",
            "}\n",
        );

        let compilation = compilation(source);

        let output = render_lowered_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Json,
        )
        .unwrap_or_else(|error| panic!("recovered lowering should remain inspectable: {error:?}"));

        let (json, diagnostics) = output.into_parts();

        let value: Value = serde_json::from_str(&json)
            .unwrap_or_else(|error| panic!("recovered lowered JSON must parse: {error}"));

        let units = value["units"].as_array().expect("lowered inspection reports its units");

        let [unit] = units.as_slice() else {
            panic!("inspection keeps the callable with its failed lowering");
        };

        assert_eq!(unit["representation"], "unavailable");
        assert_eq!(unit["unit_kind"], "callable_body");

        bray_testing::assert_goal_state_diagnostic_kind(
            &diagnostics,
            bray_diagnostics::DiagnosticKind::CheckingCallableResultRequired,
        );
    }

    #[test]
    fn recovered_parameter_names_report_syntax_diagnostics_without_units() {
        // `consume` is a keyword on purpose. The parser recovers it as a parameter without a
        // name, which leaves `consume` without a complete callable signature.
        let compilation = compilation(concat!(
            "module app;\n",
            "\n",
            "func consume(value: u64) -> u64\n",
            "{\n",
            "    return value;\n",
            "}\n",
            "\n",
            "func main() {}\n",
        ));

        let target = InspectionTarget::source(0);

        let lowered = render_lowered_inspection(&compilation, target, OutputFormat::Json)
            .unwrap_or_else(|error| panic!("lowered inspection should render: {error:?}"));

        let mir = render_mir_inspection(&compilation, target, OutputFormat::Json, false)
            .unwrap_or_else(|error| panic!("MIR inspection should render: {error:?}"));

        for output in [lowered, mir] {
            let (json, diagnostics) = output.into_parts();

            let value: Value = serde_json::from_str(&json)
                .unwrap_or_else(|error| panic!("inspection JSON must parse: {error}"));

            assert!(value["units"].as_array().is_some_and(Vec::is_empty));
            assert!(diagnostics.has_errors(), "{diagnostics:?}");
        }
    }

    #[test]
    fn source_inspection_keeps_compile_time_and_synthesized_units_visible() {
        let source = concat!(
            "module app;\n",
            "\n",
            "const answer: i32 = 42;\n",
            "\n",
            "func main()\n",
            "{\n",
            "    _ = lambda() -> i32\n",
            "    {\n",
            "        return answer;\n",
            "    };\n",
            "}\n",
        );

        let compilation = compilation(source);

        let output = render_lowered_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Json,
        )
        .unwrap_or_else(|error| {
            panic!("compile-time and synthesized units should remain inspectable: {error:?}")
        });

        let (json, diagnostics) = output.into_parts();

        let value: Value = serde_json::from_str(&json)
            .unwrap_or_else(|error| panic!("lowered inspection JSON must parse: {error}"));

        let units = value["units"]
            .as_array()
            .unwrap_or_else(|| panic!("lowered inspection must contain units"));

        assert!(
            units
                .iter()
                .any(|unit| unit["representation"] == "compile_time")
        );

        for kind in ["callable_body", "anonymous_callable"] {
            assert!(units.iter().any(|unit| unit["representation"] == "mir" && unit["mir"]["key"]["unit_kind"] == kind));
        }

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn generated_executable_host_mir_has_a_complete_structural_projection() {
        let compilation = compilation(SOURCE);

        let (_, units) =
            crate::inspection::unit::select_units(&compilation, InspectionTarget::source(0))
                .unwrap_or_else(|error| panic!("source units must be available: {error:?}"))
                .into_parts();

        let root = units
            .into_iter()
            .find(|unit| unit.value().key().kind() == BoundUnitKind::CallableBody)
            .map(|unit| unit.value().key().clone())
            .unwrap_or_else(|| panic!("test source must contain a callable body"));

        let input = ExecutableHostLoweringInput::new(
            MirUnitId::new(91),
            [root],
            test_executable_host_contract(),
            test_mir_target(),
        );

        let mir = lower_executable_host(input)
            .unwrap_or_else(|error| panic!("generated host MIR must lower: {error:?}"));

        let sources = InspectionSources::new(compilation.sources())
            .unwrap_or_else(|error| panic!("inspection sources must be available: {error:?}"));

        let model = InspectionMirUnit::from_mir(
            &mir,
            compilation
                .symbol_graph()
                .unwrap_or_else(|error| panic!("symbols must be available: {error:?}")),
            compilation
                .semantic_value_store()
                .unwrap_or_else(|error| panic!("semantic values must be available: {error:?}")),
            &sources,
        )
        .unwrap_or_else(|error| panic!("generated host MIR must project: {error:?}"));

        let value = serde_json::to_value(model)
            .unwrap_or_else(|error| panic!("generated host JSON must serialize: {error:?}"));

        assert_eq!(value["unit_kind"], "executable_host");
        assert_eq!(value["key"]["kind"], "executable_host");
        assert!(value.to_string().contains("root_execution"));
        assert!(value.to_string().contains("\"runtime_abi\""));
    }

    #[test]
    fn protected_frames_expose_states_and_runtime_references() {
        let source = concat!(
            "module app;\n",
            "\n",
            "async func main() -> i32\n",
            "{\n",
            "    let pending = child();\n",
            "    let value: i32 = await pending;\n",
            "\n",
            "    return value;\n",
            "}\n",
            "\n",
            "async func child() -> i32\n",
            "{\n",
            "    return 1;\n",
            "}\n",
        );

        let compilation = compilation(source);

        let output = render_lowered_inspection(
            &compilation,
            InspectionTarget::source(0),
            OutputFormat::Json,
        )
        .unwrap_or_else(|error| panic!("protected-frame inspection should render: {error:?}"));

        let (json, diagnostics) = output.into_parts();

        let value: Value = serde_json::from_str(&json)
            .unwrap_or_else(|error| panic!("protected-frame JSON must parse: {error}"));

        let serialized = value.to_string();

        assert!(serialized.contains("protected_async_frame"));
        assert!(serialized.contains("\"states\""));
        assert!(serialized.contains("suspension_registration"));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn position_selection_lowers_only_the_selected_unit() {
        let source = concat!(
            "module app;\n",
            "\n",
            "func first() -> i32\n",
            "{\n",
            "    return 1;\n",
            "}\n",
            "\n",
            "func second() -> i32\n",
            "{\n",
            "    return 2;\n",
            "}\n",
        );

        let offset = source
            .find("return 2")
            .unwrap_or_else(|| panic!("test source must contain the selected unit"));

        let position = bray_source::TextSize::try_from(offset)
            .unwrap_or_else(|error| panic!("test offset must fit: {error:?}"));

        let compilation = compilation(source);

        let output = render_lowered_inspection(
            &compilation,
            InspectionTarget::at(0, position),
            OutputFormat::Json,
        )
        .unwrap_or_else(|error| panic!("narrow lowered inspection should render: {error:?}"));

        let (json, diagnostics) = output.into_parts();

        let value: Value = serde_json::from_str(&json)
            .unwrap_or_else(|error| panic!("narrow lowered JSON must parse: {error}"));

        let units = value["units"].as_array().expect("lowered inspection reports its units");

        let [unit] = units.as_slice() else {
            panic!("a position selects only its owning callable");
        };

        let span = &unit["mir"]["source"]["syntax"]["span"];
        let start = span["start"].as_u64().expect("the source anchor retains its first byte");
        let end = span["end"].as_u64().expect("the source anchor retains its last byte");
        let first = u64::try_from(source.find("return 1").expect("fixture first body marker")).expect("fixture source fits");
        let second = u64::from(u32::from(position));

        assert_eq!(unit["representation"], "mir");
        assert!(first < start && start <= second && second < end);

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    fn compilation(source_text: &str) -> Compilation {
        let source = SourceInput::virtual_text(
            SourceIdentity::new(0),
            "test.bray",
            SourceVersion::new(0),
            source_text,
        );

        let package = PackageIdentity::try_new("test.package")
            .unwrap_or_else(|| panic!("test package identity must be valid"));

        Compilation::load_sources(package, vec![source])
            .unwrap_or_else(|error| panic!("test compilation must load: {error:?}"))
    }
}
