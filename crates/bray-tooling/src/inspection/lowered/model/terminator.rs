use bray_ir::{MirCleanupEdge, MirEdge, MirOperand, MirPatternPredicate, MirPlace, MirSourceAnchor, MirTerminatorKind};
use bray_symbols::{AnySymbolId, SemanticValueStore, SymbolGraph, TypeId};

use super::data::{
    InspectionMirAttribute, InspectionMirAttributeValue, InspectionMirEdge, InspectionMirNamedOperand,
    InspectionMirNamedPlace, InspectionMirNamedSymbol, InspectionMirNamedType, InspectionMirSemanticValue,
    InspectionMirTerminator, MirInspectionModelError,
};
use super::operand::{inspection_operand, inspection_place};
use super::operation::MirInspectionContext;
use super::source::inspection_source_anchor;
use super::text::{cleanup_phase, constant_text, runtime_abi_text};
use crate::inspection::{InspectionSources, InspectionSymbolIdentity, InspectionType};

pub(super) fn inspection_terminator(
    terminator: &MirTerminatorKind,
    source: &MirSourceAnchor,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
    sources: &InspectionSources<'_>,
) -> Result<InspectionMirTerminator, MirInspectionModelError> {
    let context = MirInspectionContext { symbols, semantic_values };

    let mut parts = TerminatorParts::new();

    let terminator_kind = match terminator {
        MirTerminatorKind::Goto(edge) => {
            parts.edge("target", edge, None, &context)?;

            "goto"
        }
        MirTerminatorKind::Branch { condition, then_edge, else_edge } => {
            parts.operand("condition", condition, &context)?;
            parts.edge("then", then_edge, None, &context)?;
            parts.edge("else", else_edge, None, &context)?;

            "branch"
        }
        MirTerminatorKind::PatternBranch { subject, predicate, matched, unmatched } => {
            parts.operand("subject", subject, &context)?;
            pattern_predicate(*predicate, &mut parts, &context)?;
            parts.edge("matched", matched, None, &context)?;
            parts.edge("unmatched", unmatched, None, &context)?;

            "pattern_branch"
        }
        MirTerminatorKind::RangeIterate { cursor, element_type, item, exhausted } => {
            parts.place("cursor", cursor, &context)?;
            parts.r#type("element", *element_type, &context)?;

            parts.target(String::from("item"), *item);

            parts.edge("exhausted", exhausted, None, &context)?;

            "range_iterate"
        }
        MirTerminatorKind::Switch { discriminant, cases, otherwise } => {
            parts.operand("discriminant", discriminant, &context)?;

            for (index, case) in cases.iter().enumerate() {
                parts.semantic_value(
                    format!("case[{index}]"),
                    "constant_value",
                    case.value().slot(),
                    Some(constant_text(case.value(), semantic_values)),
                );

                parts.edge(format!("case[{index}]"), case.edge(), None, &context)?;
            }

            parts.edge("otherwise", otherwise, None, &context)?;

            "switch"
        }
        MirTerminatorKind::InlineAssembly(assembly) => {
            parts.operand("inputs", assembly.inputs(), &context)?;
            parts.r#type("inputs", assembly.inputs_type(), &context)?;
            parts.r#type("output", assembly.output_type(), &context)?;

            parts.target(String::from("normal"), assembly.normal());

            for (index, alternate) in assembly.alternates().iter().enumerate() {
                parts.target(format!("alternate[{index}]"), *alternate);
            }

            "inline_assembly"
        }
        MirTerminatorKind::Return { value, report } => {
            if let Some(value) = value {
                parts.operand("value", value, &context)?;
            }

            if let Some(report) = report {
                parts.operand("report", report, &context)?;
            }

            "return"
        }
        MirTerminatorKind::Unreachable => "unreachable",
        MirTerminatorKind::Suspend {
            kind,
            payload,
            resume_state,
            resume,
            cancellation,
            registration,
            wake,
        } => {
            parts.attribute("kind", kind.as_str());

            if let Some(payload) = payload {
                parts.operand("payload", payload, &context)?;
            }

            parts.attribute("resume_state", resume_state.raw());
            parts.attribute("registration_runtime", registration.role().as_str());

            parts.attribute("registration_runtime_abi", runtime_abi_text(*registration));

            parts.attribute("wake_runtime", wake.role().as_str());
            parts.attribute("wake_runtime_abi", runtime_abi_text(*wake));
            parts.edge("resume", resume, None, &context)?;
            parts.cleanup_edge("cancellation", cancellation, &context)?;

            "suspend"
        }
        MirTerminatorKind::ForwardRunResult { result, edges } => {
            parts.operand("result", result, &context)?;
            parts.edge("completed", edges.completed(), None, &context)?;
            parts.cleanup_edge("panicked", edges.panicked(), &context)?;
            parts.cleanup_edge("cancelled", edges.cancelled(), &context)?;

            "forward_run_result"
        }
        MirTerminatorKind::CheckCallReport { completed, reported } => {
            parts.edge("completed", completed, None, &context)?;
            parts.report_edge("reported", reported, &context)?;

            "check_call_report"
        }
        MirTerminatorKind::CheckCallOutcome { completed, reported, panicked, cancelled, .. } => {
            parts.edge("completed", completed, None, &context)?;

            if let Some(reported) = reported {
                parts.report_edge("reported", reported, &context)?;
            }

            parts.report_edge("cancelled", cancelled, &context)?;
            parts.report_edge("panicked", panicked, &context)?;

            "check_call_outcome"
        }
        MirTerminatorKind::BeginCleanup(edge) => {
            parts.cleanup_edge("cleanup", edge, &context)?;

            "begin_cleanup"
        }
        MirTerminatorKind::ContinueCleanup(edge) => {
            parts.cleanup_edge("cleanup", edge, &context)?;

            "continue_cleanup"
        }
        MirTerminatorKind::Panic { report, cleanup } => {
            parts.operand("report", report, &context)?;
            parts.cleanup_edge("cleanup", cleanup, &context)?;

            "panic"
        }
        MirTerminatorKind::PropagatePanic { report, .. } => {
            parts.operand("report", report, &context)?;

            "propagate_panic"
        }
        MirTerminatorKind::PropagateCancellation { report, .. } => {
            parts.operand("report", report, &context)?;

            "propagate_cancellation"
        }
        MirTerminatorKind::CancelCurrentRun { cleanup } => {
            parts.cleanup_edge("cleanup", cleanup, &context)?;

            "cancel_current_run"
        }
    };

    Ok(InspectionMirTerminator {
        terminator_kind,
        source: inspection_source_anchor(source, symbols, sources),
        operands: parts.operands,
        places: parts.places,
        edges: parts.edges,
        attributes: parts.attributes,
        symbols: parts.symbols,
        types: parts.types,
        semantic_values: parts.semantic_values,
    })
}

struct TerminatorParts {
    operands: Vec<InspectionMirNamedOperand>,
    places: Vec<InspectionMirNamedPlace>,
    edges: Vec<InspectionMirEdge>,
    attributes: Vec<InspectionMirAttribute>,
    symbols: Vec<InspectionMirNamedSymbol>,
    types: Vec<InspectionMirNamedType>,
    semantic_values: Vec<InspectionMirSemanticValue>,
}

impl TerminatorParts {
    fn target(&mut self, role: impl Into<String>, target: bray_ir::MirBlockId) {
        self.edges.push(InspectionMirEdge {
            role: role.into(),
            target: target.slot(),
            arguments: Vec::new(),
            cleanup_phase: None,
        });
    }

    fn new() -> Self {
        Self {
            operands: Vec::new(),
            places: Vec::new(),
            edges: Vec::new(),
            attributes: Vec::new(),
            symbols: Vec::new(),
            types: Vec::new(),
            semantic_values: Vec::new(),
        }
    }

    fn operand(
        &mut self,
        role: impl Into<String>,
        operand: &MirOperand,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.operands.push(InspectionMirNamedOperand {
            role: role.into(),
            operand: inspection_operand(operand, context)?,
        });

        Ok(())
    }

    fn place(
        &mut self,
        role: impl Into<String>,
        place: &MirPlace,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.places.push(InspectionMirNamedPlace {
            role: role.into(),
            place: inspection_place(place, context)?,
        });

        Ok(())
    }

    fn edge(
        &mut self,
        role: impl Into<String>,
        edge: &MirEdge,
        cleanup_phase: Option<&'static str>,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.edges.push(InspectionMirEdge {
            role: role.into(),
            target: edge.target().slot(),
            arguments: edge
                .arguments()
                .iter()
                .map(|argument| inspection_operand(argument, context))
                .collect::<Result<_, _>>()?,
            cleanup_phase,
        });

        Ok(())
    }

    fn report_edge(
        &mut self,
        role: &str,
        edge: &bray_ir::MirCallReportEdge,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.edge(role, edge.edge(), None, context)?;

        self.place(format!("{role}_report"), edge.report(), context)
    }

    fn cleanup_edge(
        &mut self,
        role: impl Into<String>,
        edge: &MirCleanupEdge,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.edge(role, edge.edge(), Some(cleanup_phase(edge.phase())), context)
    }

    fn attribute(&mut self, name: impl Into<String>, value: impl Into<InspectionMirAttributeValue>) {
        self.attributes
            .push(InspectionMirAttribute { name: name.into(), value: value.into() });
    }

    fn symbol(&mut self, role: impl Into<String>, symbol: AnySymbolId, symbols: &SymbolGraph) {
        self.symbols.push(InspectionMirNamedSymbol {
            role: role.into(),
            symbol: InspectionSymbolIdentity::from_symbol(symbols, symbol),
        });
    }

    fn r#type(
        &mut self,
        role: impl Into<String>,
        ty: TypeId,
        context: &MirInspectionContext<'_>,
    ) -> Result<(), MirInspectionModelError> {
        self.types.push(InspectionMirNamedType {
            role: role.into(),
            r#type: InspectionType::from_type(context.semantic_values, context.symbols, ty)?,
        });

        Ok(())
    }

    fn semantic_value(&mut self, role: impl Into<String>, value_kind: &'static str, id: u32, text: Option<String>) {
        self.semantic_values
            .push(InspectionMirSemanticValue { role: role.into(), value_kind, id, text });
    }
}

fn pattern_predicate(
    predicate: MirPatternPredicate,
    parts: &mut TerminatorParts,
    context: &MirInspectionContext<'_>,
) -> Result<(), MirInspectionModelError> {
    match predicate {
        MirPatternPredicate::Literal(literal) => {
            parts.attribute("predicate", "literal");
            parts.semantic_value("predicate", "constant_value", literal.slot(), None);
        }
        MirPatternPredicate::Constant(constant) => {
            parts.attribute("predicate", "constant");
            parts.semantic_value("predicate", "constant_term", constant.slot(), None);
        }
        MirPatternPredicate::NullableAbsent => parts.attribute("predicate", "nullable_absent"),
        MirPatternPredicate::NullablePresent => parts.attribute("predicate", "nullable_present"),
        MirPatternPredicate::ActiveUnionVariant(variant) => {
            parts.attribute("predicate", "active_union_variant");
            parts.symbol("variant", variant.into(), context.symbols);
        }
        MirPatternPredicate::ProductShape(product) => {
            parts.attribute("predicate", "product_shape");
            parts.symbol("product", product.into(), context.symbols);
        }
        MirPatternPredicate::TupleShape(arity) => {
            parts.attribute("predicate", "tuple_shape");
            parts.attribute("arity", arity);
        }
        MirPatternPredicate::ArrayShape(length) => {
            parts.attribute("predicate", "array_shape");
            parts.attribute("length", length);
        }
        MirPatternPredicate::OwnedTarget => parts.attribute("predicate", "owned_target"),
    }

    Ok(())
}
