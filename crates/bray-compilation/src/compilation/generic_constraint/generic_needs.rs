//! What the bodies of generic callables need from their generic arguments.
//!
//! The package interface carries the needs, so a call in another package is checked like one in this package.

use std::collections::BTreeSet;
use std::sync::Arc;

use bray_bound_tree::{BoundBlockItem, BoundUnit, BoundUnitKey, MemoryLayoutQueryKind};
use bray_checker::{CheckerRequestContext, ConstantReferenceResolution};
use bray_diagnostics::{DiagnosticBag, DiagnosticResult};
use bray_source::SourceSpan;
use bray_symbols::{
    CallableDefinitionId, CallableInstanceData, GenericArgument, GenericNeed, SemanticValueStore, TypeData, TypeId,
};

use super::failed_uses::selected_callables;
use super::instantiation::span_of;
use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, imported_generic_needs};
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::constant::block_constant_key;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

/// The needs of a body in source order, each with the code that has it. The code of another package has no place.
pub(in crate::compilation) type WrittenNeeds = Arc<[(GenericNeed, Option<SourceSpan>)]>;

impl Compilation {
    /// Returns what the body of a callable of this package or another one needs from its generic arguments. A body with
    /// errors needs nothing.
    pub(in crate::compilation) fn generic_needs(
        &self,
        callable: CallableDefinitionId,
        cancellation: &CancellationToken,
    ) -> Result<WrittenNeeds, FactQueryError> {
        let context = self.binding_context(cancellation)?;

        if let Some(address) = context
            .imported_semantic_address(callable.symbol())
            .map_err(binding_query_error)?
        {
            let needs = imported_generic_needs(&context, address).map_err(binding_query_error)?;

            return Ok(needs.iter().map(|need| (need.clone(), None)).collect());
        }

        let Some(body) = self.callable_body_key(callable)? else {
            return Ok(WrittenNeeds::default());
        };

        let needs = self.unit_query(
            &self.state.generic_needs,
            CompilationFactKey::GenericNeeds(body.clone()),
            body.clone(),
            cancellation,
            |cancellation| {
                let mut needs = NeedCollector::new(self.semantic_value_store()?);

                self.collect_generic_needs(&body, cancellation, &mut needs)?;

                Ok((DiagnosticResult::without_diagnostics(needs.found.into()), Box::new([])))
            },
        )?;

        Ok(Arc::clone(needs.result().value()))
    }

    /// Adds the needs of a unit and of the units inside it, unless the unit has an error.
    fn collect_generic_needs(
        &self,
        key: &BoundUnitKey,
        cancellation: &CancellationToken,
        needs: &mut NeedCollector<'_>,
    ) -> Result<(), FactQueryError> {
        // Cached queries share the Arc-backed identity of the unit.
        let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
        let declared = self.declared_value_type_templates_with_cancellation(key.clone(), cancellation)?;
        let semantics = self.expression_semantics_with_cancellation(key.clone(), cancellation)?;
        let storage = self.storage_plan_with_cancellation(key.clone(), cancellation)?;

        // The diagnostics of a storage plan include those of the results that it is made from.
        if storage.result().diagnostics().has_errors() {
            return Ok(());
        }

        let bound = bound.result().value();
        let semantics = semantics.result().value();
        let storage = storage.result().value();

        let Some(constants) = self.open_block_constants(bound, cancellation)? else {
            return Ok(());
        };

        for (constant, written_at) in constants {
            needs.add(constant, written_at);
        }

        let checker = self.checker_context(cancellation)?;

        for (template, written_at) in self.written_types(bound, declared.result().value()) {
            if let Some(ty) = self.resolve_declared_type(template, cancellation)? {
                needs.add_type(ty, written_at, GenericNeed::FixedSize);
            }
        }

        for (expression, node) in bound.tree().expressions() {
            let written_at = span_of(node.origin().source_anchor());

            if let Some(ty) = semantics.types().expression(expression).filter(|ty| !ty.is_recovered()) {
                needs.add_type(ty.ty(), written_at, GenericNeed::Type);
            }

            let Some(selection) = semantics.selections().expression(expression) else {
                continue;
            };

            for (callable, dispatch) in selected_callables(selection) {
                // A call that gives concrete arguments was checked where it is written.
                if dispatch.is_none() && needs.values.substitution_is_concrete(callable.substitution()) {
                    continue;
                }

                if let Some(measured) = measured_type(&checker, needs.values, callable)? {
                    needs.add_type(measured, written_at, GenericNeed::FixedSize);
                }

                let callable = needs
                    .values
                    .intern_callable_instance(callable)
                    .map_err(FactQueryError::SemanticValueStore)?;

                needs.add(GenericNeed::Call { callable, dispatch }, written_at);
            }
        }

        for plan in storage
            .access_plans()
            .iter()
            .filter(|plan| bray_checker::takes_place_value(storage, **plan))
        {
            let taken = storage.access(plan.access()).expect("an access plan names its access");

            let node = bound
                .view()
                .expression(plan.expression())
                .expect("an access plan names an expression of its unit");

            let written_at = span_of(node.origin().source_anchor());

            needs.add_type(taken.reached_type(), written_at, GenericNeed::FixedSize);
        }

        for nested in bound.nested_units() {
            self.collect_generic_needs(nested, cancellation, needs)?;
        }

        Ok(())
    }

    /// Returns the constants of a unit that depend on its generic parameters, or `None` when a constant has an error.
    fn open_block_constants(
        &self,
        bound: &BoundUnit,
        cancellation: &CancellationToken,
    ) -> Result<Option<Vec<(GenericNeed, SourceSpan)>>, FactQueryError> {
        let constants = bound.tree().blocks().flat_map(|(_, block)| {
            block.items().iter().filter_map(|item| match item {
                BoundBlockItem::LocalConstant(constant) => constant.symbol(),
                BoundBlockItem::LocalBinding(_) | BoundBlockItem::Expression(_) => None,
            })
        });

        let mut open = Vec::new();
        let mut diagnostics = DiagnosticBag::new();

        for constant in constants {
            let resolved = self.block_constant_reference(bound, constant, cancellation, &mut diagnostics)?;

            if diagnostics.has_errors() {
                return Ok(None);
            }

            if let ConstantReferenceResolution::Term(term) = resolved {
                let ty = self.block_constant_type(bound, constant, cancellation)?;
                let written_at = span_of(block_constant_key(bound, constant).source());

                open.push((GenericNeed::Constant { term, ty }, written_at));
            }
        }

        Ok(Some(open))
    }
}

/// Returns the type whose layout a call such as `size_of<T>()` asks for.
fn measured_type(
    checker: &CompilationCheckerContext<'_>,
    values: &SemanticValueStore,
    callable: CallableInstanceData,
) -> Result<Option<TypeId>, FactQueryError> {
    let query = checker
        .implementation_hook(callable.definition().symbol())
        .map_err(FactQueryError::from)?
        .and_then(|query| MemoryLayoutQueryKind::for_implementation_hook(query.hook()));

    if query.is_none() {
        return Ok(None);
    }

    let arguments = values.generic_substitution_data(callable.substitution()).bindings();

    let [argument] = arguments else {
        panic!("a layout query has one generic argument: {arguments:?}");
    };

    let GenericArgument::Type(ty) = argument.argument() else {
        panic!("a layout query takes a type: {argument:?}");
    };

    Ok(Some(ty))
}

/// Collects each need once, at the first code that has it.
struct NeedCollector<'values> {
    values: &'values SemanticValueStore,
    found: Vec<(GenericNeed, Option<SourceSpan>)>,
    known: BTreeSet<GenericNeed>,
}

impl<'values> NeedCollector<'values> {
    fn new(values: &'values SemanticValueStore) -> Self {
        Self { values, found: Vec::new(), known: BTreeSet::new() }
    }

    fn add(&mut self, need: GenericNeed, written_at: SourceSpan) {
        if self.known.insert(need.clone()) {
            self.found.push((need, Some(written_at)));
        }
    }

    /// Adds what the body needs from a type, unless the type was checked where it is written.
    fn add_type(&mut self, ty: TypeId, written_at: SourceSpan, need: impl FnOnce(TypeId) -> GenericNeed) {
        if self.values.type_is_concrete(ty) {
            return;
        }

        let need = need(ty);

        // The place that gives a type argument checks the argument itself.
        let is_parameter = matches!(self.values.type_data(ty), TypeData::TypeParameter(_));

        if !(is_parameter && matches!(need, GenericNeed::Type(_))) {
            self.add(need, written_at);
        }
    }
}
