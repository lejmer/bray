use bray_binder::BindingQueryContext;
use bray_bound_tree::{BoundExpression, BoundExpressionId};
use bray_checker::resolve_type_expression_template;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{AnySymbolId, SelfTypeContext, TypeData, TypeId};
use bray_syntax::GenericArgumentListSyntax;

use crate::compilation::Compilation;
use crate::compilation::binder::{CompilationBindingContext, binding_query_error, type_binder};
use crate::compilation::checker::CompilationCheckerContext;
use crate::compilation::substitution::contextual_self_type;
use crate::fact::FactQueryError;

impl Compilation {
    pub(in crate::compilation) fn member_receiver_type(
        &self,
        context: &CompilationBindingContext<'_>,
        unit: &bray_bound_tree::BoundUnit,
        types: &bray_bound_tree::CheckedExpressionTypes,
        expression: BoundExpressionId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Option<TypeId>, FactQueryError> {
        let Some(BoundExpression::Name(name)) = unit.view().expression(expression) else {
            return Ok(types.expression(expression).filter(|ty| !ty.is_recovered()).map(|ty| ty.ty()));
        };

        if !name.target().is_compile_time_qualifier() {
            return Ok(types.expression(expression).filter(|ty| !ty.is_recovered()).map(|ty| ty.ty()));
        }

        let bray_bound_tree::BoundReferenceTarget::Surface(symbol) = name.target() else {
            unreachable!("type qualifier retains a surface declaration");
        };

        let owner = context
            .symbols()
            .symbol_for_key(unit.key().declared_owner())
            .expect("member unit retains its owner");

        if matches!(
            symbol,
            AnySymbolId::Trait(_)
                | AnySymbolId::InherentImplementation(_)
                | AnySymbolId::NamedTraitImplementation(_)
                | AnySymbolId::UnnamedTraitImplementation(_)
        ) {
            let Some(self_context) = bray_symbols::SelfTypeContext::try_new(symbol)
                .filter(|self_context| context.symbols().enclosing_self_type_context(owner) == Some(*self_context))
            else {
                return Ok(None);
            };

            return context
                .semantic_values()
                .intern_type(TypeData::ContextualSelf(self_context))
                .map(Some)
                .map_err(FactQueryError::SemanticValueStore);
        }

        let anchor = name.origin().source_anchor();

        let source = self.anchor_source(anchor);

        let arguments = name.generic_argument_list().map(|anchor| {
            anchor
                .find_descendant::<GenericArgumentListSyntax>(|anchor| context.syntax(anchor))
                .expect("bound generic argument list retains its syntax")
        });

        let bound = type_binder(context, owner)
            .map_err(binding_query_error)?
            .bind_type_reference(symbol, source, anchor.text_range(source), arguments.as_ref())
            .map_err(binding_query_error)?;

        *diagnostics = diagnostics.merged(bound.diagnostics());

        let checked = self.checked_constant_terms(bound.value())?;

        *diagnostics = diagnostics.merged(checked.diagnostics());

        let Some(ty) = resolve_type_expression_template(context.semantic_values(), bound.value(), checked.value())
        else {
            return Ok(None);
        };

        bray_checker::normalize_type_valued_members(&CompilationCheckerContext::new(*context), ty, diagnostics)
            .map(Some)
            .map_err(FactQueryError::from)
    }

    /// Returns the type that field access, indexing, slicing and method calls select on: the target of every borrow
    /// and box that the subject holds, as implicit projection describes.
    pub(in crate::compilation::operation) fn resolve_access_subject_type(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        ty: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<TypeId, FactQueryError> {
        let subjects = self.access_subject_types(binding_context, ty, diagnostics)?;

        Ok(*subjects.last().expect("an access has a subject"))
    }

    /// Returns the types that an access can select on, from the type of the receiver to the innermost type that its
    /// borrows and boxes lead to.
    pub(super) fn access_subject_types(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        receiver: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        let mut subjects = vec![receiver];
        let mut ty = receiver;

        loop {
            ty = self.resolve_contextual_self_type(binding_context, ty, diagnostics)?;

            if ty != receiver {
                subjects.push(ty);
            }

            match binding_context.semantic_values().type_data(ty) {
                TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. } => ty = *target,
                _ => return Ok(subjects),
            }
        }
    }

    /// Replaces a contextual `Self` with the type it stands for, except in a trait, where `Self` stays abstract.
    pub(in crate::compilation) fn resolve_contextual_self_type(
        &self,
        binding_context: &CompilationBindingContext<'_>,
        mut ty: TypeId,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<TypeId, FactQueryError> {
        loop {
            match binding_context.semantic_values().type_data(ty) {
                TypeData::ContextualSelf(SelfTypeContext::Implementation(implementation)) => {
                    ty = self.resolve_implementation_self_type(binding_context, *implementation, diagnostics)?;
                }
                TypeData::ContextualSelf(SelfTypeContext::Trait(_)) => return Ok(ty),
                TypeData::ContextualSelf(context) => {
                    ty = contextual_self_type(binding_context, *context)?;
                }
                _ => return Ok(ty),
            }
        }
    }
}
