use std::collections::BTreeMap;

use bray_binder::{BindingQueryContext, SymbolQueryProvider};
use bray_symbols::{
    CallableSignatureQuery, ConstantDefinitionState, ConstantTermData, ConstantTermId, ImplementationRequirementKey,
    ImplementationSymbolId, PredicateDefinitionState, SymbolQueryRequest, TraitConstantMemberDefinitionQuery,
    TraitMemberFulfillmentId, TraitMemberRequirementId, TraitPredicateMemberDefinitionQuery,
    TraitTypeFulfillmentValueQuery, TypeExpressionTemplate,
};

use crate::compilation::implementation::{self, implementation_constant_instance, own_implementation_instance};
use crate::compilation::{Compilation, binder::CompilationBindingContext};
use crate::fact::{CancellationToken, FactQueryError};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum MemberKind {
    Callable,
    Constant,
    Type,
    Predicate,
    Constructor,
    CallableOverload,
    Finalizer,
    Destructor,
    ScopeEnter,
    ScopeExit,
}

impl MemberKind {
    /// Whether a declaration of a member of this kind states a name.
    pub(super) const fn has_name(self) -> bool {
        match self {
            Self::Callable | Self::Constant | Self::Type | Self::Predicate | Self::CallableOverload => true,
            Self::Constructor | Self::Finalizer | Self::Destructor | Self::ScopeEnter | Self::ScopeExit => false,
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum MemberSlot {
    Named(MemberKind, bray_symbols::SymbolName),
    Constructor,
    Finalizer,
    Destructor,
    ScopeEnter,
    ScopeExit,
}

pub(super) fn trait_requirements(trait_symbol: &bray_symbols::TraitSymbol) -> Vec<TraitMemberRequirementId> {
    trait_symbol
        .callable_members()
        .iter()
        .copied()
        .map(TraitMemberRequirementId::Callable)
        .chain(
            trait_symbol
                .constant_members()
                .iter()
                .copied()
                .map(TraitMemberRequirementId::Constant),
        )
        .chain(trait_symbol.type_members().iter().copied().map(TraitMemberRequirementId::Type))
        .chain(
            trait_symbol
                .predicate_members()
                .iter()
                .copied()
                .map(TraitMemberRequirementId::Predicate),
        )
        .chain(
            trait_symbol
                .finalizer_requirements()
                .iter()
                .copied()
                .map(TraitMemberRequirementId::Finalizer),
        )
        .chain(
            trait_symbol
                .destructor_requirements()
                .iter()
                .copied()
                .map(TraitMemberRequirementId::Destructor),
        )
        .chain(
            trait_symbol
                .scope_enter_requirements()
                .iter()
                .copied()
                .map(TraitMemberRequirementId::ScopeEnter),
        )
        .chain(
            trait_symbol
                .scope_exit_requirements()
                .iter()
                .copied()
                .map(TraitMemberRequirementId::ScopeExit),
        )
        .collect()
}

pub(super) fn implementation_fulfillments(
    symbols: &bray_symbols::SymbolGraph,
    implementation: ImplementationSymbolId,
) -> Result<Vec<TraitMemberFulfillmentId>, FactQueryError> {
    macro_rules! collect {
        ($implementation:expr) => {{
            let implementation = $implementation.ok_or_else(|| {
                crate::compilation::SemanticQueryFailure::contract(
                    crate::compilation::SemanticQueryContext::Symbol(implementation.into_any()),
                    crate::compilation::SemanticQueryViolation::Missing(
                        crate::compilation::SemanticDataKind::Implementation,
                    ),
                )
            })?;

            implementation
                .callable_fulfillments()
                .iter()
                .copied()
                .map(TraitMemberFulfillmentId::Callable)
                .chain(
                    implementation
                        .constant_fulfillments()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::Constant),
                )
                .chain(
                    implementation
                        .type_fulfillments()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::Type),
                )
                .chain(
                    implementation
                        .predicate_fulfillments()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::Predicate),
                )
                .chain(
                    implementation
                        .constructors()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::Constructor),
                )
                .chain(
                    implementation
                        .callable_overloads()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::CallableOverload),
                )
                .chain(
                    implementation
                        .finalizers()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::Finalizer),
                )
                .chain(
                    implementation
                        .destructors()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::Destructor),
                )
                .chain(
                    implementation
                        .scope_enter_fulfillments()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::ScopeEnter),
                )
                .chain(
                    implementation
                        .scope_exit_fulfillments()
                        .iter()
                        .copied()
                        .map(TraitMemberFulfillmentId::ScopeExit),
                )
                .collect()
        }};
    }

    Ok(match implementation {
        ImplementationSymbolId::UnnamedTrait(id) => {
            collect!(symbols.unnamed_trait_implementation(id))
        }
        ImplementationSymbolId::NamedTrait(id) => {
            collect!(symbols.named_trait_implementation(id))
        }
        ImplementationSymbolId::Inherent(_) => {
            let symbol = implementation.into_any();

            return Err(crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Symbol(symbol),
                crate::compilation::SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: crate::compilation::SemanticSymbolCategory::TraitImplementation,
                    actual: symbol.kind(),
                },
            )
            .into());
        }
    })
}

pub(super) fn sort_by_symbol_key<T>(
    symbols: &bray_symbols::SymbolGraph,
    imported: Option<&bray_symbols::ImportedSymbolSkeleton>,
    values: &mut [T],
    symbol: impl Fn(&T) -> bray_symbols::AnySymbolId,
) -> Result<(), FactQueryError> {
    for value in values.iter() {
        let symbol = symbol(value);

        let key = symbols
            .symbol_key(symbol)
            .or_else(|| imported.and_then(|symbols| symbols.symbol_key(symbol)));

        if key.is_none() {
            return Err(crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Symbol(symbol),
                crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::SymbolKey),
            )
            .into());
        }
    }

    values.sort_by(|left, right| {
        let left = symbols
            .symbol_key(symbol(left))
            .or_else(|| imported.and_then(|symbols| symbols.symbol_key(symbol(left))));

        let right = symbols
            .symbol_key(symbol(right))
            .or_else(|| imported.and_then(|symbols| symbols.symbol_key(symbol(right))));

        match (left, right) {
            (Some(left), Some(right)) => left.cmp(right),
            // Both graphs are immutable across this sort, so prevalidation makes this fallback
            // unreachable without hiding a query failure in the comparison callback.
            _ => std::cmp::Ordering::Equal,
        }
    });

    Ok(())
}

pub(super) fn member_slot(
    symbols: &bray_symbols::SymbolGraph,
    imported: Option<&bray_symbols::ImportedSymbolSkeleton>,
    symbol: bray_symbols::AnySymbolId,
    kind: MemberKind,
) -> Result<MemberSlot, FactQueryError> {
    match kind {
        MemberKind::Constructor => return Ok(MemberSlot::Constructor),
        MemberKind::Finalizer => return Ok(MemberSlot::Finalizer),
        MemberKind::Destructor => return Ok(MemberSlot::Destructor),
        MemberKind::ScopeEnter => return Ok(MemberSlot::ScopeEnter),
        MemberKind::ScopeExit => return Ok(MemberSlot::ScopeExit),
        MemberKind::Callable
        | MemberKind::Constant
        | MemberKind::Type
        | MemberKind::Predicate
        | MemberKind::CallableOverload => {}
    }

    let name = symbols
        .member_name(symbol)
        .or_else(|| imported.and_then(|symbols| symbols.member_name(symbol)))
        .cloned()
        .ok_or_else(|| {
            crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Symbol(symbol),
                crate::compilation::SemanticQueryViolation::Missing(crate::compilation::SemanticDataKind::MemberName),
            )
        })?;

    Ok(MemberSlot::Named(kind, name))
}

pub(super) const fn requirement_kind(requirement: TraitMemberRequirementId) -> MemberKind {
    match requirement {
        TraitMemberRequirementId::Callable(_) => MemberKind::Callable,
        TraitMemberRequirementId::Constant(_) => MemberKind::Constant,
        TraitMemberRequirementId::Type(_) => MemberKind::Type,
        TraitMemberRequirementId::Predicate(_) => MemberKind::Predicate,
        TraitMemberRequirementId::Finalizer(_) => MemberKind::Finalizer,
        TraitMemberRequirementId::Destructor(_) => MemberKind::Destructor,
        TraitMemberRequirementId::ScopeEnter(_) => MemberKind::ScopeEnter,
        TraitMemberRequirementId::ScopeExit(_) => MemberKind::ScopeExit,
    }
}

pub(super) const fn fulfillment_kind(fulfillment: TraitMemberFulfillmentId) -> MemberKind {
    match fulfillment {
        TraitMemberFulfillmentId::Callable(_) => MemberKind::Callable,
        TraitMemberFulfillmentId::Constant(_) => MemberKind::Constant,
        TraitMemberFulfillmentId::Type(_) => MemberKind::Type,
        TraitMemberFulfillmentId::Predicate(_) => MemberKind::Predicate,
        TraitMemberFulfillmentId::Constructor(_) => MemberKind::Constructor,
        TraitMemberFulfillmentId::CallableOverload(_) => MemberKind::CallableOverload,
        TraitMemberFulfillmentId::Finalizer(_) => MemberKind::Finalizer,
        TraitMemberFulfillmentId::Destructor(_) => MemberKind::Destructor,
        TraitMemberFulfillmentId::ScopeEnter(_) => MemberKind::ScopeEnter,
        TraitMemberFulfillmentId::ScopeExit(_) => MemberKind::ScopeExit,
    }
}

pub(super) fn type_fulfillment_bindings(
    symbols: &bray_symbols::SymbolGraph,
    imported: Option<&bray_symbols::ImportedSymbolSkeleton>,
    binding_context: &CompilationBindingContext<'_>,
    requirements: &[TraitMemberRequirementId],
    fulfillments: &BTreeMap<MemberSlot, Vec<TraitMemberFulfillmentId>>,
    diagnostics: &mut bray_diagnostics::DiagnosticBag,
) -> Result<BTreeMap<bray_symbols::TraitTypeMemberSymbolId, TypeExpressionTemplate>, FactQueryError> {
    let mut bindings = BTreeMap::new();

    for requirement in requirements {
        let TraitMemberRequirementId::Type(member) = requirement else {
            continue;
        };

        let slot = member_slot(symbols, imported, requirement.symbol(), MemberKind::Type)?;

        let Some(TraitMemberFulfillmentId::Type(fulfillment)) =
            fulfillments.get(&slot).and_then(|matches| matches.first())
        else {
            continue;
        };

        let value = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<TraitTypeFulfillmentValueQuery>::new(*fulfillment))
            .map_err(crate::compilation::binder::binding_query_error)?;

        *diagnostics = diagnostics.merged(value.diagnostics());

        bindings.insert(*member, value.value().clone());
    }

    Ok(bindings)
}

/// Returns every other form of a constant that an implementation has for its trait, with the declaration that gives the
/// constant its value there. A constant that needs the generic arguments of the implementation has no value to compare yet.
pub(super) fn constant_names(
    context: &CompilationBindingContext<'_>,
    implementation: ImplementationSymbolId,
    implemented: ImplementationRequirementKey,
    requirements: &[TraitMemberRequirementId],
    diagnostics: &mut bray_diagnostics::DiagnosticBag,
) -> Result<BTreeMap<ConstantTermId, ConstantTermId>, FactQueryError> {
    let values = context.semantic_values();
    let application = values.trait_application_data(implemented.trait_application());
    let fulfillments = implementation::implementation_fulfillments(context, implementation)?;
    let own = own_implementation_instance(context, implementation)?;
    let mut names = BTreeMap::new();

    for requirement in requirements {
        let TraitMemberRequirementId::Constant(member) = requirement else {
            continue;
        };

        let Some(instance) = implementation_constant_instance(
            context,
            fulfillments.constants,
            *member,
            application.substitution(),
            own,
            diagnostics,
        )?
        else {
            continue;
        };

        let name = values
            .intern_constant_term(ConstantTermData::TraitConstant { requirement: implemented, member: *member })
            .map_err(FactQueryError::SemanticValueStore)?;

        let form = |selected_implementation| {
            values
                .intern_constant_term(ConstantTermData::DefinitionApplication {
                    definition: instance.definition(),
                    substitution: instance.substitution(),
                    selected_implementation,
                })
                .map_err(FactQueryError::SemanticValueStore)
        };

        let declaration = form(instance.selected_implementation())?;

        // A name inside the implementation leads straight to the constant, without the implementation.
        names.extend([(name, declaration), (form(None)?, declaration)]);
    }

    Ok(names)
}

pub(super) fn subject_lifecycle_fulfillments(
    compilation: &Compilation,
    values: &bray_symbols::SemanticValueStore,
    subject: bray_symbols::TypeId,
    cancellation: &CancellationToken,
    diagnostics: &mut bray_diagnostics::DiagnosticBag,
) -> Result<BTreeMap<MemberSlot, (bray_symbols::AnySymbolId, bray_symbols::CallableSymbolId)>, FactQueryError> {
    let subject = values.type_data(subject);

    let bray_symbols::TypeData::Named { definition, .. } = subject else {
        return Ok(BTreeMap::new());
    };

    let surface = compilation.type_associated_surface_result_with_cancellation(*definition, cancellation)?;

    *diagnostics = diagnostics.merged(surface.diagnostics());

    let mut fulfillments = BTreeMap::new();

    for member in surface.value().lifecycle_members() {
        let slot = match member.slot() {
            bray_symbols::TypeAssociatedLifecycleSlot::Finalizer => MemberSlot::Finalizer,
            bray_symbols::TypeAssociatedLifecycleSlot::Destructor => MemberSlot::Destructor,
            bray_symbols::TypeAssociatedLifecycleSlot::PrimaryConstructor
            | bray_symbols::TypeAssociatedLifecycleSlot::ScopeEnter
            | bray_symbols::TypeAssociatedLifecycleSlot::ScopeExit => continue,
        };

        let callable = bray_symbols::CallableSymbolId::try_from_any(member.id()).ok_or_else(|| {
            crate::compilation::SemanticQueryFailure::contract(
                crate::compilation::SemanticQueryContext::Symbol(member.id()),
                crate::compilation::SemanticQueryViolation::UnexpectedSymbolKind {
                    expected: crate::compilation::SemanticSymbolCategory::Callable,
                    actual: member.id().kind(),
                },
            )
        })?;

        fulfillments.insert(slot, (member.id(), callable));
    }

    Ok(fulfillments)
}

pub(super) fn requirement_has_default(
    binding_context: &CompilationBindingContext<'_>,
    requirement: TraitMemberRequirementId,
    diagnostics: &mut bray_diagnostics::DiagnosticBag,
) -> Result<bool, FactQueryError> {
    match requirement {
        TraitMemberRequirementId::Callable(requirement) => {
            let signature = binding_context
                .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(requirement.into()))
                .map_err(crate::compilation::binder::binding_query_error)?;

            *diagnostics = diagnostics.merged(signature.diagnostics());

            Ok(signature.value().has_body())
        }
        TraitMemberRequirementId::Constant(requirement) => {
            let definition = binding_context
                .resolve_symbol_query(SymbolQueryRequest::<TraitConstantMemberDefinitionQuery>::new(requirement))
                .map_err(crate::compilation::binder::binding_query_error)?;

            *diagnostics = diagnostics.merged(definition.diagnostics());

            Ok(matches!(definition.value(), ConstantDefinitionState::Defined(_)))
        }
        TraitMemberRequirementId::Predicate(requirement) => {
            let definition = binding_context
                .resolve_symbol_query(SymbolQueryRequest::<TraitPredicateMemberDefinitionQuery>::new(requirement))
                .map_err(crate::compilation::binder::binding_query_error)?;

            *diagnostics = diagnostics.merged(definition.diagnostics());

            Ok(matches!(definition.value(), PredicateDefinitionState::Defined(_)))
        }
        TraitMemberRequirementId::Type(_)
        | TraitMemberRequirementId::Finalizer(_)
        | TraitMemberRequirementId::Destructor(_)
        | TraitMemberRequirementId::ScopeEnter(_)
        | TraitMemberRequirementId::ScopeExit(_) => Ok(false),
    }
}
