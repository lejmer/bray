use std::collections::{BTreeMap, BTreeSet};

use bray_diagnostics::DiagnosticBag;
use bray_symbols::{BorrowKind, DeclaredCopyContract, GenericArgument, GenericParameterSymbolId, TypeData, TypeId};

use crate::{
    CheckerOutcome, CheckerQueryError, CheckerQueryResult, CheckerRequestContext, CheckerUnitView, SemanticUnitContext,
};

pub(super) fn storage_copyable_types<C>(
    request: CheckerUnitView<'_, C>,
    storage: &bray_bound_tree::StoragePlan,
) -> CheckerQueryResult<(BTreeSet<TypeId>, DiagnosticBag), C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut resolver = CopyabilityResolver::new(request);

    for plan in storage.access_plans().iter().filter(|plan| {
        matches!(
            plan.purpose(),
            bray_bound_tree::StorageAccessPurpose::Copy | bray_bound_tree::StorageAccessPurpose::ValueTransfer
        )
    }) {
        let access = storage.access(plan.access()).expect("checked transfer has committed storage");

        resolver.resolve(access.reached_type())?;
    }

    Ok(resolver.into_parts())
}

/// Returns the types among these that have a copy contract in the supplied static context.
pub(crate) fn copyable_types<C>(
    context: &C,
    semantic_context: &SemanticUnitContext,
    types: impl IntoIterator<Item = TypeId>,
) -> CheckerQueryResult<BTreeSet<TypeId>, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut resolver = CopyabilityResolver::with_premises(context, CopyPremises::Unit(semantic_context));

    for ty in types {
        resolver.resolve(ty)?;
    }

    Ok(resolver.into_parts().0)
}

/// Checks whether one semantic type has a copy contract in the supplied static context.
pub fn type_is_copyable<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> CheckerOutcome<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    if request.is_cancelled() {
        return CheckerOutcome::Cancelled;
    }

    let mut resolver = CopyabilityResolver::new(request);

    copyability_outcome(&mut resolver, ty)
}

/// Checks whether one semantic type has a copy contract in an explicit declaration context.
pub fn type_is_copyable_in_context<C>(
    context: &C,
    semantic_context: &SemanticUnitContext,
    ty: TypeId,
) -> CheckerOutcome<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    if context.cancellation().is_cancelled() {
        return CheckerOutcome::Cancelled;
    }

    let mut resolver = CopyabilityResolver::with_premises(context, CopyPremises::Unit(semantic_context));

    copyability_outcome(&mut resolver, ty)
}

/// Checks whether a type has a copy contract where the types in `known` have one.
pub(crate) fn type_is_copyable_with<C>(
    context: &C,
    known: &[TypeId],
    ty: TypeId,
    diagnostics: &mut DiagnosticBag,
) -> CheckerQueryResult<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut resolver = CopyabilityResolver::with_premises(context, CopyPremises::Types(known));
    let copyable = resolver.resolve(ty)?;

    diagnostics.extend(resolver.diagnostics);

    Ok(copyable)
}

/// Checks whether one closed semantic type has a copy contract.
pub fn closed_type_is_copyable<C>(context: &C, ty: TypeId) -> CheckerOutcome<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    if context.cancellation().is_cancelled() {
        return CheckerOutcome::Cancelled;
    }

    let mut resolver = CopyabilityResolver::with_premises(context, CopyPremises::Types(&[]));

    copyability_outcome(&mut resolver, ty)
}

fn copyability_outcome<C>(
    resolver: &mut CopyabilityResolver<'_, C>,
    ty: TypeId,
) -> CheckerOutcome<bool, C::UpstreamError>
where
    C: CheckerRequestContext + ?Sized,
{
    match resolver.resolve(ty) {
        Ok(copyable) => {
            let diagnostics = std::mem::take(&mut resolver.diagnostics);

            CheckerOutcome::Complete(bray_diagnostics::DiagnosticResult::new(copyable, diagnostics))
        }
        Err(CheckerQueryError::Cancelled) => CheckerOutcome::Cancelled,
        Err(CheckerQueryError::Upstream(error)) => CheckerOutcome::UpstreamFailure(error),
    }
}

/// What says that a type that depends on generic parameters is copyable.
#[derive(Clone, Copy)]
enum CopyPremises<'analysis> {
    /// The constraints in force in a unit.
    Unit(&'analysis SemanticUnitContext),
    /// These types are copyable, and no others.
    Types(&'analysis [TypeId]),
}

struct CopyabilityResolver<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    context: &'analysis C,
    premises: CopyPremises<'analysis>,
    cache: BTreeMap<TypeId, bool>,
    active: BTreeSet<TypeId>,
    diagnostics: DiagnosticBag,
}

impl<'analysis, C> CopyabilityResolver<'analysis, C>
where
    C: CheckerRequestContext + ?Sized,
{
    fn new(request: CheckerUnitView<'analysis, C>) -> Self {
        Self::with_premises(request.context(), CopyPremises::Unit(request.semantic_context()))
    }

    fn with_premises(context: &'analysis C, premises: CopyPremises<'analysis>) -> Self {
        Self {
            context,
            premises,
            cache: BTreeMap::new(),
            active: BTreeSet::new(),
            diagnostics: DiagnosticBag::new(),
        }
    }

    fn resolve(&mut self, ty: TypeId) -> CheckerQueryResult<bool, C::UpstreamError> {
        if let Some(copyable) = self.cache.get(&ty) {
            return Ok(*copyable);
        }

        if !self.active.insert(ty) {
            return Ok(false);
        }

        let copyable = self.resolve_uncached(ty)?;

        self.active.remove(&ty);
        self.cache.insert(ty, copyable);

        Ok(copyable)
    }

    fn into_parts(self) -> (BTreeSet<TypeId>, DiagnosticBag) {
        let copyable = self
            .cache
            .into_iter()
            .filter_map(|(ty, copyable)| copyable.then_some(ty))
            .collect();

        (copyable, self.diagnostics)
    }

    fn resolve_uncached(&mut self, ty: TypeId) -> CheckerQueryResult<bool, C::UpstreamError> {
        let data = self.context.semantic_values().type_data(ty);

        match data {
            TypeData::Error | TypeData::ExactInteger { .. } => Ok(true),
            TypeData::Borrow { kind: BorrowKind::Shared, .. } | TypeData::Callable(_) => Ok(true),
            TypeData::Tuple(elements) => {
                for element in elements.iter().copied() {
                    if !self.resolve(element)? {
                        return Ok(false);
                    }
                }

                Ok(true)
            }
            TypeData::Array { element, .. } | TypeData::Nullable(element) => self.resolve(*element),
            TypeData::Named { definition, substitution } => {
                let symbols = self.context.available_compiler_known_symbols();

                if let Some(role) = match definition {
                    bray_symbols::NamedTypeSymbolId::Struct(definition) => symbols.symbol_representation(*definition),
                    bray_symbols::NamedTypeSymbolId::Union(definition) => symbols.symbol_representation(*definition),
                } {
                    return Ok(role.numeric_kind().is_some()
                        || matches!(
                            role,
                            bray_compiler_known::RepresentationRole::ScalarBool
                                | bray_compiler_known::RepresentationRole::ScalarChar
                                | bray_compiler_known::RepresentationRole::Unit
                                | bray_compiler_known::RepresentationRole::Never
                                | bray_compiler_known::RepresentationRole::String
                                | bray_compiler_known::RepresentationRole::Range
                                | bray_compiler_known::RepresentationRole::RawPointer
                                | bray_compiler_known::RepresentationRole::FunctionPointer
                                | bray_compiler_known::RepresentationRole::DevicePointer
                        ));
                }

                let representation = self.context.declared_type_representation(*definition)?;

                // The storage-flow result owns diagnostics independently of representation queries.
                self.diagnostics.add_range(representation.diagnostics().iter().cloned());

                match representation.value().copy_contract() {
                    DeclaredCopyContract::Absent => Ok(false),
                    DeclaredCopyContract::Unconditional => Ok(true),
                    DeclaredCopyContract::Conditional => {
                        let substitution = self.context.semantic_values().generic_substitution_data(*substitution);

                        for parameter in representation.value().copy_dependencies() {
                            let Some(GenericArgument::Type(argument)) =
                                substitution.argument_for(GenericParameterSymbolId::Type(*parameter))
                            else {
                                return Ok(false);
                            };

                            if !self.resolve(argument)? {
                                return Ok(false);
                            }
                        }

                        Ok(true)
                    }
                }
            }
            TypeData::TypeParameter(_) | TypeData::ContextualSelf(_) | TypeData::TypeValuedMemberProjection { .. } => {
                match self.premises {
                    CopyPremises::Unit(unit) => self.context.statically_establishes_copyability(unit, ty),
                    CopyPremises::Types(known) => Ok(known.contains(&ty)),
                }
            }
            TypeData::FlexibleArray(_)
            | TypeData::Slice(_)
            | TypeData::Generator(_)
            | TypeData::Borrow { kind: BorrowKind::Mutable, .. }
            | TypeData::TraitView(_)
            | TypeData::OwnedIndirection { .. } => Ok(false),
        }
    }
}
