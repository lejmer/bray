//! Typed semantic-selection inspection records.

use bray_bound_tree::{
    BoundCallableTarget, BoundReferenceTarget, CheckedSemanticSelections, ConstructionTarget, ConversionTarget,
    IndexTarget, OperatorTarget, SelectedConversion, SelectedIterationProtocolOperation, SelectedIterationSource,
    SelectedOperation, SelectedPropagation, SelectedPropagationBoundary, SelectedTraitView, SemanticSelection,
};
use bray_symbols::{
    AnyLocalSymbolId, CallableInstanceData, ImplementationInstanceId, ImplementationRequirementKey,
    LocalSymbolSnapshot, SemanticValueStore, SymbolGraph, TypeId,
};
use serde::Serialize;

use crate::inspection::{InspectionSymbolIdentity, InspectionType, TypeInspectionError};

#[derive(Serialize)]
pub(super) struct InspectionSelectionEntry {
    expression: u32,
    selection_kind: &'static str,
    target: Option<InspectionSelectionTarget>,
}

impl InspectionSelectionEntry {
    pub(super) const fn expression(&self) -> u32 {
        self.expression
    }

    pub(super) const fn selection_kind(&self) -> &'static str {
        self.selection_kind
    }

    pub(super) fn target_text(&self) -> Option<String> {
        self.target.as_ref().map(InspectionSelectionTarget::text)
    }
}

#[derive(Serialize)]
#[serde(tag = "target_kind", rename_all = "snake_case")]
enum InspectionSelectionTarget {
    Surface {
        symbol: InspectionSymbolIdentity,
    },
    Local {
        symbol_kind: &'static str,
        region: u32,
        id: u32,
        name: Option<String>,
    },
    Indirect {
        r#type: InspectionType,
    },
    TraitViewCall {
        member: InspectionSymbolIdentity,
        slot: u32,
        defaults: u32,
        r#type: InspectionType,
    },
    TraitViewFormation {
        subject: InspectionType,
        view: InspectionType,
        witnesses: Vec<InspectionImplementationEvidence>,
    },
    BuiltInOperator {
        operator: &'static str,
    },
    TraitOperator {
        operator: &'static str,
        member: InspectionSymbolIdentity,
        fulfillment: InspectionSymbolIdentity,
        evidence: Box<InspectionImplementationEvidence>,
    },
    TraitConstraintOperator {
        operator: &'static str,
        member: InspectionSymbolIdentity,
        requirement: Box<InspectionRequirement>,
    },
    BuiltInIndex {
        operation: &'static str,
    },
    CustomIndex {
        capability: &'static str,
        member: InspectionSymbolIdentity,
        fulfillment: InspectionSymbolIdentity,
        evidence: Box<InspectionImplementationEvidence>,
    },
    TraitConstraintIndex {
        capability: &'static str,
        member: InspectionSymbolIdentity,
        requirement: Box<InspectionRequirement>,
    },
    Construction {
        callable: InspectionSymbolIdentity,
        evidence: Box<InspectionImplementationEvidence>,
    },
    Conversion {
        conversion: Box<InspectionConversion>,
    },
    Implementation {
        evidence: Box<InspectionImplementationEvidence>,
    },
    Iteration {
        #[serde(flatten)]
        iteration: Box<InspectionIteration>,
    },
    ScopedUse {
        enter: InspectionSymbolIdentity,
        exit: InspectionSymbolIdentity,
        source_type: InspectionType,
        capability_type: InspectionType,
    },
    Propagation {
        boundary: &'static str,
        result_type: Option<InspectionType>,
        error_conversion: Option<Box<InspectionConversion>>,
    },
}

impl InspectionSelectionTarget {
    fn text(&self) -> String {
        match self {
            Self::Surface { symbol } => symbol.text(),
            Self::Local { symbol_kind, region, id, name } => {
                let name = name.as_ref().map(|name| format!(" {name}")).unwrap_or_default();

                format!("{symbol_kind}{name} [local:{region}:{id}]")
            }
            Self::Indirect { r#type } => format!("indirect {}", r#type.text()),
            Self::TraitViewCall { member, slot, .. } => {
                format!("trait view {} [{slot}]", member.text())
            }
            Self::TraitViewFormation { subject, view, .. } => {
                format!("{} as {}", subject.text(), view.text())
            }
            Self::BuiltInOperator { operator } => format!("built-in {operator}"),
            Self::TraitOperator { operator, fulfillment, .. } => format!("trait {operator} via {}", fulfillment.text()),
            Self::TraitConstraintOperator { operator, member, .. } => {
                format!("trait {operator} via constraint for {}", member.text())
            }
            Self::BuiltInIndex { operation } => format!("built-in {operation}"),
            Self::CustomIndex { capability, fulfillment, .. } => {
                format!("custom {capability} index via {}", fulfillment.text())
            }
            Self::TraitConstraintIndex { capability, member, .. } => {
                format!("custom {capability} index via constraint for {}", member.text())
            }
            Self::Construction { callable, .. } => {
                format!("type-form construction via {}", callable.text())
            }
            Self::Conversion { conversion } => conversion.text(),
            Self::Implementation { evidence } => evidence.text(),
            Self::Iteration { iteration } => format!(
                "{} iteration via {} then {}",
                iteration.mode,
                iteration.iterate.callable().text(),
                iteration.next.callable().text()
            ),
            Self::ScopedUse { enter, exit, .. } => {
                format!("enter {} then exit {}", enter.text(), exit.text())
            }
            Self::Propagation { boundary, result_type, .. } => result_type.as_ref().map_or_else(
                || format!("propagate within {boundary}"),
                |result_type| format!("propagate to {boundary} as {}", result_type.text()),
            ),
        }
    }
}

#[derive(Serialize)]
struct InspectionRequirement {
    subject: InspectionType,
    required_trait: InspectionSymbolIdentity,
}

#[derive(Serialize)]
struct InspectionImplementationEvidence {
    #[serde(flatten)]
    requirement: InspectionRequirement,
    implementation: InspectionSymbolIdentity,
}

impl InspectionImplementationEvidence {
    fn text(&self) -> String {
        format!(
            "{} for {} via {}",
            self.requirement.required_trait.display_name(),
            self.requirement.subject.text(),
            self.implementation.display_name()
        )
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum InspectionProtocolOperation {
    Implemented {
        member: InspectionSymbolIdentity,
        fulfillment: InspectionSymbolIdentity,
        evidence: Box<InspectionImplementationEvidence>,
    },
    Constrained {
        member: InspectionSymbolIdentity,
        requirement: Box<InspectionRequirement>,
    },
}

impl InspectionProtocolOperation {
    /// Returns the function that a call names.
    fn callable(&self) -> &InspectionSymbolIdentity {
        match self {
            Self::Implemented { fulfillment, .. } => fulfillment,
            Self::Constrained { member, .. } => member,
        }
    }
}

#[derive(Serialize)]
struct InspectionIteration {
    mode: &'static str,
    source_type: InspectionType,
    cursor_type: InspectionType,
    element_type: InspectionType,
    iterate: InspectionProtocolOperation,
    next: InspectionProtocolOperation,
}

#[derive(Serialize)]
struct InspectionConversion {
    source_type: InspectionType,
    target_type: InspectionType,
    rule: InspectionConversionRule,
}

impl InspectionConversion {
    fn text(&self) -> String {
        format!(
            "{} {} -> {}",
            self.rule.kind_name(),
            self.source_type.text(),
            self.target_type.text()
        )
    }
}

#[derive(Serialize)]
#[serde(tag = "rule_kind", rename_all = "snake_case")]
enum InspectionConversionRule {
    CallableContract,
    Identity,
    NullablePresent,
    BuiltInScalar,
    CVariadicPromotion,
    Composite {
        components: Vec<InspectionConversion>,
    },
    Trait {
        member: InspectionSymbolIdentity,
        fulfillment: InspectionSymbolIdentity,
        evidence: Box<InspectionImplementationEvidence>,
    },
    TraitConstraint {
        member: InspectionSymbolIdentity,
        requirement: Box<InspectionRequirement>,
    },
}

impl InspectionConversionRule {
    const fn kind_name(&self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::CallableContract => "callable_contract",
            Self::NullablePresent => "nullable present",
            Self::BuiltInScalar => "built-in scalar",
            Self::CVariadicPromotion => "C variadic promotion",
            Self::Composite { .. } => "composite",
            Self::Trait { .. } => "trait",
            Self::TraitConstraint { .. } => "trait constraint",
        }
    }
}

pub(super) fn selection_entries(
    selections: &CheckedSemanticSelections,
    locals: &LocalSymbolSnapshot,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<Vec<InspectionSelectionEntry>, TypeInspectionError> {
    selections
        .entries()
        .iter()
        .map(|entry| {
            Ok(InspectionSelectionEntry {
                expression: entry.expression().ordinal(),
                selection_kind: selection_kind(entry.selection()),
                target: selection_target(entry.selection(), locals, symbols, semantic_values)?,
            })
        })
        .chain(selections.box_views().map(|(expression, view)| {
            Ok(InspectionSelectionEntry {
                expression: expression.ordinal(),
                selection_kind: "box_view",
                target: Some(view_target(view, symbols, semantic_values)?),
            })
        }))
        .collect()
}

pub(super) const fn selection_kind(selection: &SemanticSelection) -> &'static str {
    match selection {
        SemanticSelection::Reference(_) => "reference",
        SemanticSelection::CallableReference(_) => "callable_reference",
        SemanticSelection::StaticReference(_) => "static_reference",
        SemanticSelection::Call(_) => "call",
        SemanticSelection::Operation(operation) => operation.kind().as_str(),
        SemanticSelection::Iteration(_) => "iteration",
        SemanticSelection::ScopedUse(_) => "scoped_use",
        SemanticSelection::Propagation(_) => "propagation",
    }
}

fn selection_target(
    selection: &SemanticSelection,
    locals: &LocalSymbolSnapshot,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<Option<InspectionSelectionTarget>, TypeInspectionError> {
    match selection {
        SemanticSelection::Reference(target) => reference_target(*target, locals, symbols).map(Some),
        SemanticSelection::CallableReference(reference) => Ok(Some(InspectionSelectionTarget::Surface {
            symbol: InspectionSymbolIdentity::from_symbol(symbols, reference.callable().definition().symbol()),
        })),
        SemanticSelection::StaticReference(reference) => Ok(Some(InspectionSelectionTarget::Surface {
            symbol: InspectionSymbolIdentity::from_symbol(symbols, reference.template().declaration().into()),
        })),
        SemanticSelection::Call(call) => callable_target(call.target(), locals, symbols, semantic_values).map(Some),
        SemanticSelection::Operation(operation) => operation_target(operation, symbols, semantic_values).map(Some),
        SemanticSelection::Iteration(iteration) => iteration_target(iteration, symbols, semantic_values).map(Some),
        SemanticSelection::ScopedUse(selection) => Ok(Some(InspectionSelectionTarget::ScopedUse {
            enter: callable_identity(symbols, selection.enter().0),
            exit: callable_identity(symbols, selection.exit().0),
            source_type: InspectionType::from_type(semantic_values, symbols, selection.source_type())?,
            capability_type: InspectionType::from_type(semantic_values, symbols, selection.capability_type())?,
        })),
        SemanticSelection::Propagation(propagation) => {
            propagation_target(propagation, symbols, semantic_values).map(Some)
        }
    }
}

fn propagation_target(
    propagation: &SelectedPropagation,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    let boundary = match propagation.boundary() {
        Some(SelectedPropagationBoundary::Callable) => "callable",
        Some(SelectedPropagationBoundary::YieldRegion(_)) => "yield_region",
        None => "current_run",
    };

    let result_type = propagation
        .result_type()
        .map(|ty| InspectionType::from_type(semantic_values, symbols, ty))
        .transpose()?;

    let error_conversion = propagation
        .error_conversion()
        .map(|conversion| inspection_conversion(conversion, symbols, semantic_values))
        .transpose()?
        .map(Box::new);

    Ok(InspectionSelectionTarget::Propagation { boundary, result_type, error_conversion })
}

fn reference_target(
    target: BoundReferenceTarget,
    locals: &LocalSymbolSnapshot,
    symbols: &SymbolGraph,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    match target {
        BoundReferenceTarget::Entry(input) => reference_target(input.into(), locals, symbols),
        BoundReferenceTarget::Local(local) => Ok(local_target(local, locals)),
        BoundReferenceTarget::Surface(symbol) => Ok(InspectionSelectionTarget::Surface {
            symbol: InspectionSymbolIdentity::from_symbol(symbols, symbol),
        }),
    }
}

fn callable_target(
    target: BoundCallableTarget,
    locals: &LocalSymbolSnapshot,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    match target {
        BoundCallableTarget::Declaration(instance) => Ok(InspectionSelectionTarget::Surface {
            symbol: InspectionSymbolIdentity::from_symbol(symbols, instance.definition().symbol()),
        }),
        BoundCallableTarget::Predicate(instance) => Ok(InspectionSelectionTarget::Surface {
            symbol: InspectionSymbolIdentity::from_symbol(symbols, instance.definition().into_any()),
        }),
        BoundCallableTarget::Anonymous(callable) => Ok(local_target(callable.into(), locals)),
        BoundCallableTarget::TraitView { member, slot, defaults, ty } => Ok(InspectionSelectionTarget::TraitViewCall {
            member: callable_identity(symbols, member),
            slot: slot.raw(),
            defaults: defaults.raw(),
            r#type: InspectionType::from_type(semantic_values, symbols, ty)?,
        }),
        BoundCallableTarget::Indirect(ty) => indirect_target(semantic_values, symbols, ty),
    }
}

fn view_target(
    view: &SelectedTraitView,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    let mut witnesses = view.witnesses().collect::<Vec<_>>();

    witnesses.sort_unstable();
    witnesses.dedup();

    Ok(InspectionSelectionTarget::TraitViewFormation {
        subject: InspectionType::from_type(semantic_values, symbols, view.requirement.subject())?,
        view: InspectionType::from_type(semantic_values, symbols, view.result_type)?,
        witnesses: witnesses
            .into_iter()
            .map(|witness| implementation_evidence(witness.requirement(), witness.witness(), symbols, semantic_values))
            .collect::<Result<_, _>>()?,
    })
}

fn operation_target(
    operation: &SelectedOperation,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    match operation {
        SelectedOperation::TraitView(view) => view_target(view, symbols, semantic_values),
        SelectedOperation::Member(target) => Ok(InspectionSelectionTarget::Surface {
            symbol: InspectionSymbolIdentity::from_symbol(symbols, target.member()),
        }),
        SelectedOperation::Construction(construction) => match construction.target() {
            ConstructionTarget::Struct(symbol) => Ok(InspectionSelectionTarget::Surface {
                symbol: InspectionSymbolIdentity::from_symbol(symbols, symbol.into()),
            }),
            ConstructionTarget::UnionVariant(symbol) => Ok(InspectionSelectionTarget::Surface {
                symbol: InspectionSymbolIdentity::from_symbol(symbols, symbol.into()),
            }),
            ConstructionTarget::TypeForm { callable, requirement, witness } => {
                Ok(InspectionSelectionTarget::Construction {
                    callable: callable_identity(symbols, callable),
                    evidence: Box::new(implementation_evidence(requirement, witness, symbols, semantic_values)?),
                })
            }
        },
        SelectedOperation::Operator { target, .. } => operator_target(*target, symbols, semantic_values),
        SelectedOperation::CompoundAssignment(selection) => {
            operator_target(selection.target(), symbols, semantic_values)
        }
        SelectedOperation::Index { target, .. } => index_target(*target, symbols, semantic_values),
        SelectedOperation::Conversion(conversion) => Ok(InspectionSelectionTarget::Conversion {
            conversion: Box::new(inspection_conversion(conversion, symbols, semantic_values)?),
        }),
        SelectedOperation::Implementation(witness) => Ok(InspectionSelectionTarget::Implementation {
            evidence: Box::new(implementation_evidence(
                witness.requirement(),
                witness.witness(),
                symbols,
                semantic_values,
            )?),
        }),
    }
}

fn operator_target(
    target: OperatorTarget,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    match target {
        OperatorTarget::BuiltIn(operator) => {
            Ok(InspectionSelectionTarget::BuiltInOperator { operator: operator.as_str() })
        }
        OperatorTarget::Trait {
            operator,
            member,
            fulfillment,
            requirement,
            witness,
            ..
        } => Ok(InspectionSelectionTarget::TraitOperator {
            operator: operator.as_str(),
            member: callable_identity(symbols, member),
            fulfillment: callable_identity(symbols, fulfillment),
            evidence: Box::new(implementation_evidence(requirement, witness, symbols, semantic_values)?),
        }),
        OperatorTarget::TraitConstraint { operator, member, requirement, .. } => {
            Ok(InspectionSelectionTarget::TraitConstraintOperator {
                operator: operator.as_str(),
                member: callable_identity(symbols, member),
                requirement: Box::new(inspection_requirement(requirement, symbols, semantic_values)?),
            })
        }
    }
}

fn index_target(
    target: IndexTarget,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    let operation = match target {
        IndexTarget::ArrayElement => "array_element",
        IndexTarget::SliceElement => "slice_element",
        IndexTarget::ArraySlice => "array_slice",
        IndexTarget::Slice => "slice",
        IndexTarget::RawElement => "raw_element",
        IndexTarget::RawRange => "raw_range",
        IndexTarget::Custom {
            borrow_kind,
            member,
            fulfillment,
            requirement,
            witness,
        } => {
            return Ok(InspectionSelectionTarget::CustomIndex {
                capability: borrow_kind.as_str(),
                member: callable_identity(symbols, member),
                fulfillment: callable_identity(symbols, fulfillment),
                evidence: Box::new(implementation_evidence(requirement, witness, symbols, semantic_values)?),
            });
        }
        IndexTarget::TraitConstraint { borrow_kind, member, requirement } => {
            return Ok(InspectionSelectionTarget::TraitConstraintIndex {
                capability: borrow_kind.as_str(),
                member: callable_identity(symbols, member),
                requirement: Box::new(inspection_requirement(requirement, symbols, semantic_values)?),
            });
        }
    };

    Ok(InspectionSelectionTarget::BuiltInIndex { operation })
}

fn inspection_conversion(
    conversion: &SelectedConversion,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionConversion, TypeInspectionError> {
    let rule = match conversion.target() {
        ConversionTarget::Identity => InspectionConversionRule::Identity,
        ConversionTarget::CallableContract => InspectionConversionRule::CallableContract,
        ConversionTarget::NullablePresent => InspectionConversionRule::NullablePresent,
        ConversionTarget::BuiltInScalar => InspectionConversionRule::BuiltInScalar,
        ConversionTarget::CVariadicPromotion => InspectionConversionRule::CVariadicPromotion,
        ConversionTarget::Composite(components) => InspectionConversionRule::Composite {
            components: components
                .iter()
                .map(|component| inspection_conversion(component, symbols, semantic_values))
                .collect::<Result<_, _>>()?,
        },
        ConversionTarget::Trait { member, fulfillment, requirement, witness } => InspectionConversionRule::Trait {
            member: callable_identity(symbols, *member),
            fulfillment: callable_identity(symbols, *fulfillment),
            evidence: Box::new(implementation_evidence(*requirement, *witness, symbols, semantic_values)?),
        },
        ConversionTarget::TraitConstraint { member, requirement } => InspectionConversionRule::TraitConstraint {
            member: callable_identity(symbols, *member),
            requirement: Box::new(inspection_requirement(*requirement, symbols, semantic_values)?),
        },
    };

    Ok(InspectionConversion {
        source_type: InspectionType::from_type(semantic_values, symbols, conversion.source_type())?,
        target_type: InspectionType::from_type(semantic_values, symbols, conversion.target_type())?,
        rule,
    })
}

fn iteration_target(
    iteration: &SelectedIterationSource,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    Ok(InspectionSelectionTarget::Iteration {
        iteration: Box::new(InspectionIteration {
            mode: iteration.mode().as_str(),
            source_type: InspectionType::from_type(semantic_values, symbols, iteration.source_type())?,
            cursor_type: InspectionType::from_type(semantic_values, symbols, iteration.cursor_type())?,
            element_type: InspectionType::from_type(semantic_values, symbols, iteration.element_type())?,
            iterate: protocol_operation(iteration.iterable(), symbols, semantic_values)?,
            next: protocol_operation(iteration.iterator(), symbols, semantic_values)?,
        }),
    })
}

fn protocol_operation(
    operation: SelectedIterationProtocolOperation,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionProtocolOperation, TypeInspectionError> {
    let member = callable_identity(symbols, operation.member());
    let requirement = operation.requirement();

    Ok(match operation.witness() {
        Some(witness) => InspectionProtocolOperation::Implemented {
            member,
            fulfillment: callable_identity(symbols, operation.callable()),
            evidence: Box::new(implementation_evidence(requirement, witness, symbols, semantic_values)?),
        },
        None => InspectionProtocolOperation::Constrained {
            member,
            requirement: Box::new(inspection_requirement(requirement, symbols, semantic_values)?),
        },
    })
}

fn implementation_evidence(
    requirement: ImplementationRequirementKey,
    witness: ImplementationInstanceId,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionImplementationEvidence, TypeInspectionError> {
    let implementation = semantic_values.implementation_instance_data(witness);

    Ok(InspectionImplementationEvidence {
        requirement: inspection_requirement(requirement, symbols, semantic_values)?,
        implementation: InspectionSymbolIdentity::from_symbol(symbols, implementation.definition().into_any()),
    })
}

fn inspection_requirement(
    requirement: ImplementationRequirementKey,
    symbols: &SymbolGraph,
    semantic_values: &SemanticValueStore,
) -> Result<InspectionRequirement, TypeInspectionError> {
    let application = semantic_values.trait_application_data(requirement.trait_application());

    Ok(InspectionRequirement {
        subject: InspectionType::from_type(semantic_values, symbols, requirement.subject())?,
        required_trait: InspectionSymbolIdentity::from_symbol(symbols, application.definition().into()),
    })
}

fn callable_identity(symbols: &SymbolGraph, callable: CallableInstanceData) -> InspectionSymbolIdentity {
    InspectionSymbolIdentity::from_symbol(symbols, callable.definition().symbol())
}

fn indirect_target(
    semantic_values: &SemanticValueStore,
    symbols: &SymbolGraph,
    ty: TypeId,
) -> Result<InspectionSelectionTarget, TypeInspectionError> {
    Ok(InspectionSelectionTarget::Indirect {
        r#type: InspectionType::from_type(semantic_values, symbols, ty)?,
    })
}

fn local_target(target: AnyLocalSymbolId, locals: &LocalSymbolSnapshot) -> InspectionSelectionTarget {
    let (id, name) = local_identity(target, locals).unwrap_or_else(|| {
        panic!(
            "selected local must belong to its retained snapshot: target={target:?}, region={:?}",
            locals.region()
        )
    });

    InspectionSelectionTarget::Local {
        symbol_kind: target.kind().as_str(),
        region: target.region().raw(),
        id,
        name,
    }
}

fn local_identity(target: AnyLocalSymbolId, locals: &LocalSymbolSnapshot) -> Option<(u32, Option<String>)> {
    match target {
        AnyLocalSymbolId::Binding(target) => locals
            .binding(target)
            .map(|symbol| (target.ordinal(), Some(symbol.name().as_str().to_owned()))),
        AnyLocalSymbolId::Constant(target) => locals
            .constant(target)
            .map(|symbol| (target.ordinal(), Some(symbol.name().as_str().to_owned()))),
        // A checked anonymous-call target identifies the callable in its own child region.
        // Its identity needs no name lookup in the caller's local snapshot.
        AnyLocalSymbolId::AnonymousCallable(target) => Some((target.ordinal(), None)),
        AnyLocalSymbolId::AnonymousCallableParameter(target) => locals
            .anonymous_parameter(target)
            .map(|symbol| (target.ordinal(), Some(symbol.name().as_str().to_owned()))),
        AnyLocalSymbolId::PostconditionResult(target) => {
            locals.postcondition_result(target).map(|_| (target.ordinal(), None))
        }
    }
}

#[cfg(test)]
mod tests {
    use bray_compilation::{CancellationToken, Compilation, QueryPriority};
    use bray_source::{SourceId, SourceIdentity, SourceInput, SourceVersion};
    use bray_symbols::PackageIdentity;

    #[test]
    fn anonymous_target_uses_its_own_region_outside_the_callers_snapshot() {
        let input = SourceInput::virtual_text(
            SourceIdentity::new(0),
            "nested.bray",
            SourceVersion::new(0),
            r#"
module example;

func main()
{
    let handler = lambda(value: i32)
    {
        value;
    };
}
"#,
        );

        let compilation = Compilation::load_sources(
            PackageIdentity::try_new("test.package").expect("fixture package identity must be valid"),
            vec![input],
        );

        let units = compilation
            .bound_units_for_source(
                SourceId::stored(0).expect("fixture `SourceId::stored` call must succeed"),
                &CancellationToken::new(),
                QueryPriority::Interactive,
            )
            .expect("fixture `bound_units_for_source` call must succeed");

        let caller = units[0].value().local_symbols();
        let child = units[1].value().local_symbols();
        let callable = child.anonymous_callables()[0].id();

        assert!(caller.anonymous_callable(callable).is_none());
        assert_ne!(caller.region(), callable.region());

        let target = super::local_target(callable.into(), caller);

        assert_eq!(
            serde_json::to_value(target).expect("fixture JSON must serialize"),
            serde_json::json!({
                "target_kind": "local",
                "symbol_kind": "anonymous_callable",
                "region": child.region().raw(),
                "id": callable.ordinal(),
                "name": null,
            })
        );

        let parameter = child.anonymous_parameters()[0].id();

        let panic = std::panic::catch_unwind(|| super::local_target(parameter.into(), caller))
            .err()
            .expect("named locals must still belong to their snapshot");

        let message = bray_testing::panic_payload_text(panic.as_ref());

        assert!(message.contains("AnonymousCallableParameter"));
        assert!(message.contains("region"));
    }
}
