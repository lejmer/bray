use std::collections::BTreeMap;

use bray_binder::SymbolQueryProvider;
use bray_bound_tree::{
    BoundBlockItem, BoundExpression, BoundReferenceTarget, BoundUnit, DeclaredValueTypeTemplates, DeclaredValueTypeTerm,
};
use bray_declarations::SyntaxAnchor;
use bray_diagnostics::{Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel};
use bray_diagnostics::{DiagnosticLabelKind, DiagnosticNote, DiagnosticNoteKind, SeverityKind};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, CallableSignatureQuery, CallableSymbolId, DeclaredStorageShape, GenericArgument,
    GenericConstraintObligationKey, GenericOwnerId, NamedTypeSymbolId, ProofOutcome, SymbolQueryRequest, TypeData,
    TypeId,
};

use crate::compilation::state::Compilation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Checks the types that a body writes for its local values and box storage policies.
    pub(in crate::compilation) fn written_body_type_diagnostics(
        &self,
        bound: &BoundUnit,
        declared: &DeclaredValueTypeTemplates,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut written = BTreeMap::new();

        for (_, block) in bound.tree().blocks() {
            for item in block.items() {
                match item {
                    BoundBlockItem::LocalBinding(binding) => {
                        if let Some(reference) = binding.declared_type() {
                            written.insert(DeclaredValueTypeTerm::Pattern(binding.pattern()), reference.syntax());
                        }
                    }
                    BoundBlockItem::LocalConstant(constant) => {
                        let term = match constant.symbol() {
                            Some(symbol) => DeclaredValueTypeTerm::Value(BoundReferenceTarget::Local(symbol.into())),
                            None => DeclaredValueTypeTerm::Expression(constant.initializer()),
                        };

                        written.insert(term, constant.declared_type().syntax());
                    }
                    BoundBlockItem::Expression(_) => {}
                }
            }
        }

        for (expression, node) in bound.tree().expressions() {
            if let BoundExpression::BoxConstruction(construction) = node
                && let Some(policy) = construction.policy()
            {
                written.insert(DeclaredValueTypeTerm::BoxStoragePolicy(expression), policy.syntax());
            }
        }

        let mut diagnostics = DiagnosticBag::new();

        for evidence in declared.evidence() {
            let Some(syntax) = written.get(&evidence.term()) else {
                continue;
            };

            if let Some(ty) = self.resolve_declared_type(evidence.template(), cancellation)? {
                self.report_type_applications(ty, span_of(*syntax), cancellation, &mut diagnostics)?;
            }
        }

        Ok(diagnostics)
    }

    /// Checks the types of the fields of a struct or union.
    pub(in crate::compilation) fn field_type_diagnostics(
        &self,
        definition: NamedTypeSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;
        let symbols = self.symbol_graph()?;

        let members: Vec<_> = match representation.value().storage() {
            DeclaredStorageShape::Structure(members) => members
                .iter()
                .map(|member| (member.field().map(AnySymbolId::from), member.ty()))
                .collect(),
            DeclaredStorageShape::Union(variants) => variants
                .iter()
                .flat_map(|variant| variant.members())
                .map(|member| (member.field().map(AnySymbolId::from), member.ty()))
                .collect(),
        };

        let mut diagnostics = DiagnosticBag::new();

        for (field, template) in members {
            let Some(anchor) = field.and_then(|field| symbols.declaration_syntax_anchor(field)) else {
                continue;
            };

            if let Some(ty) = self.resolve_declared_type(template, cancellation)? {
                self.report_type_applications(ty, span_of(anchor), cancellation, &mut diagnostics)?;
            }
        }

        Ok(diagnostics)
    }

    /// Checks the parameter and result types of a callable.
    pub(in crate::compilation) fn signature_type_diagnostics(
        &self,
        callable: CallableSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let signature = self
            .binding_context(cancellation)?
            .resolve_symbol_query(SymbolQueryRequest::<CallableSignatureQuery>::new(callable))
            .map_err(crate::compilation::binder::binding_query_error)?;

        let symbols = self.symbol_graph()?;
        let mut diagnostics = DiagnosticBag::new();
        let anchor = |symbol: AnySymbolId| symbols.declaration_syntax_anchor(symbol).map(span_of);

        // A signature with errors was reported where it is written.
        if signature.diagnostics().has_errors() {
            return Ok(diagnostics);
        }

        let template = signature.value();
        let values = self.semantic_value_store()?;

        let parameters = template
            .parameter_type_templates(values)
            .expect("a checked signature has a callable type with one type for each parameter");

        for (parameter, ty) in template.parameters().iter().zip(&parameters) {
            if let Some(span) = anchor((*parameter).into())
                && let Some(ty) = self.resolve_declared_type(ty, cancellation)?
            {
                self.report_type_applications(ty, span, cancellation, &mut diagnostics)?;
            }
        }

        if let Some(span) = anchor(callable.into_any())
            && let Some(ty) = self.resolve_declared_type(template.result(), cancellation)?
        {
            self.report_type_applications(ty, span, cancellation, &mut diagnostics)?;
        }

        Ok(diagnostics)
    }

    /// Reports each concrete application of a generic type or trait inside a written type whose `with(...)` clauses don't
    /// hold. An open application is checked where it becomes concrete.
    pub(in crate::compilation) fn report_type_applications(
        &self,
        ty: TypeId,
        span: SourceSpan,
        cancellation: &CancellationToken,
        diagnostics: &mut DiagnosticBag,
    ) -> Result<(), FactQueryError> {
        let mut failed = Vec::new();

        self.failed_type_applications(ty, cancellation, &mut failed)?;

        if failed.is_empty() {
            return Ok(());
        }

        let checker = self.checker_context(cancellation)?;

        for application in failed {
            diagnostics.add(
                Diagnostic::new(
                    DiagnosticId::from_index(diagnostics.len()),
                    DiagnosticKind::CheckingGenericTypeConstraintUnsatisfied,
                    SeverityKind::Error,
                )
                .with_arg(DiagnosticArg::actual_type(
                    bray_checker::diagnostic_type(&checker, application).map_err(FactQueryError::from)?,
                ))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnsatisfiedTypeConstraint, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::MeetTypeConstraints)),
            );
        }

        Ok(())
    }

    fn failed_type_applications(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
        failed: &mut Vec<TypeId>,
    ) -> Result<(), FactQueryError> {
        let values = self.semantic_value_store()?;

        let (definition, substitution) = match values.type_data(ty) {
            TypeData::Named { definition, substitution } => (definition.into_any(), *substitution),
            TypeData::TraitView(application) => {
                let application = values.trait_application_data(*application);

                (AnySymbolId::from(application.definition()), application.substitution())
            }
            TypeData::Borrow { target: part, .. }
            | TypeData::Array { element: part, .. }
            | TypeData::FlexibleArray(part)
            | TypeData::Slice(part)
            | TypeData::Nullable(part)
            | TypeData::OwnedIndirection { target: part, .. } => {
                return self.failed_type_applications(*part, cancellation, failed);
            }
            TypeData::Tuple(elements) => {
                for element in elements.iter().copied() {
                    self.failed_type_applications(element, cancellation, failed)?;
                }

                return Ok(());
            }
            TypeData::Callable(callable) => {
                for parameter in callable.parameters() {
                    self.failed_type_applications(parameter.ty(), cancellation, failed)?;
                }

                return self.failed_type_applications(callable.result(), cancellation, failed);
            }
            TypeData::Error
            | TypeData::ExactInteger { .. }
            | TypeData::Generator(_)
            | TypeData::ContextualSelf(_)
            | TypeData::TypeParameter(_)
            | TypeData::TypeValuedMemberProjection { .. } => return Ok(()),
        };

        for binding in values.generic_substitution_data(substitution).bindings() {
            if let GenericArgument::Type(argument) = binding.argument() {
                self.failed_type_applications(argument, cancellation, failed)?;
            }
        }

        if !values.substitution_is_concrete(substitution) {
            return Ok(());
        }

        let owner = GenericOwnerId::try_new(definition).expect("a named type or trait owns its constraints");

        let outcome = self.generic_constraint_satisfaction_with_cancellation(
            GenericConstraintObligationKey::new(owner, substitution),
            cancellation,
        )?;

        if *outcome.value() == ProofOutcome::Disproven {
            failed.push(ty);
        }

        Ok(())
    }
}

fn span_of(anchor: SyntaxAnchor) -> SourceSpan {
    SourceSpan::new(anchor.source_id(), anchor.range())
}
