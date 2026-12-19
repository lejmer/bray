//! The type conditions that the type of a static must satisfy.

use std::collections::BTreeSet;

use bray_compiler_known::ImplementationHook;
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticBag, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticName, DiagnosticNote, DiagnosticNoteKind, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{BorrowKind, StaticStorageDuration, StaticSymbolId, TypeCondition, TypeData, TypeId};
use bray_syntax::StaticDeclarationSyntax;

use super::Compilation;
use super::memory_fields::MemoryField;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Checks the type of a static. No code can finish a static, so its type must be disposable. A static outlives every
    /// borrow, so what a `Guarded` in it holds must be self-contained. Every thread can reach a product static, so threads
    /// must be able to share it. A thread-local static has an instance on every
    /// thread, so no part of its type can require the main thread.
    ///
    /// An extern static names storage that its provider owns and ends, and a `mut` static is reached only through raw
    /// pointers, so the rules about borrows of the storage don't apply to them.
    pub(in crate::compilation) fn static_type_condition_diagnostics(
        &self,
        declaration: StaticSymbolId,
        cancellation: &CancellationToken,
    ) -> Result<DiagnosticBag, FactQueryError> {
        let mut diagnostics = DiagnosticBag::new();
        let template = self.static_instance_template(declaration)?;

        // A declaration with errors was reported where it is written.
        if template.diagnostics().has_errors() {
            return Ok(diagnostics);
        }

        let anchor = self
            .symbol_graph()?
            .static_symbol(declaration)
            .and_then(|record| record.syntax_anchor())
            .expect("a source static keeps its declaration syntax");

        let syntax = anchor
            .find_descendant::<StaticDeclarationSyntax>(self.syntax_tree())
            .expect("a source static anchors its declaration syntax");

        if syntax.static_declaration_modifiers().extern_token().is_some() {
            return Ok(diagnostics);
        }

        let Some(ty) = self.resolve_declared_type(template.value().declared_type(), cancellation)? else {
            return Ok(diagnostics);
        };

        let premises = self.declared_type_conditions(declaration.into(), cancellation)?;
        let mut unmet = Vec::new();

        if !self.type_condition_holds(TypeCondition::Disposable, ty, &premises, cancellation)? {
            unmet.push((TypeCondition::Disposable, ty, DiagnosticNoteKind::EndStaticAnywhere));
        }

        if syntax.mut_token().is_none() {
            let shared = self
                .semantic_value_store()?
                .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: ty })?;

            if template.value().duration() == StaticStorageDuration::Product
                && !self.type_condition_holds(TypeCondition::Transferable, shared, &premises, cancellation)?
            {
                unmet.push((TypeCondition::Transferable, shared, DiagnosticNoteKind::ShareProductStatic));
            }

            for content in self.guarded_contents(ty, cancellation)? {
                if !self.type_condition_holds(TypeCondition::SelfContained, content, &premises, cancellation)? {
                    unmet.push((
                        TypeCondition::SelfContained,
                        content,
                        DiagnosticNoteKind::GuardSelfContainedContent,
                    ));
                }
            }
        }

        let written = syntax.type_expression().range();
        let span = SourceSpan::new(anchor.source_id(), written);
        let checker = self.checker_context(cancellation)?;

        if template.value().duration() == StaticStorageDuration::ExactThread
            && self
                .held_thread_conditions(&[ty], cancellation)?
                .contains(&self.execution_predicate_term(ImplementationHook::MainThreadExecution)?)
        {
            diagnostics.add(
                Diagnostic::new(
                    DiagnosticId::from_index(diagnostics.len()),
                    DiagnosticKind::CheckingThreadLocalStaticMainThreadType,
                    SeverityKind::Error,
                )
                .with_arg(DiagnosticArg::actual_type(
                    bray_checker::diagnostic_type(&checker, ty).map_err(FactQueryError::from)?,
                ))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::MainThreadOnlyType, span))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::KeepMainThreadStateOwned)),
            );
        }

        for (condition, ty, note) in unmet {
            diagnostics.add(
                Diagnostic::new(
                    DiagnosticId::from_index(diagnostics.len()),
                    DiagnosticKind::CheckingTypeConditionNotSatisfied,
                    SeverityKind::Error,
                )
                .with_arg(DiagnosticArg::actual_type(
                    bray_checker::diagnostic_type(&checker, ty).map_err(FactQueryError::from)?,
                ))
                .with_arg(DiagnosticArg::declaration_name(DiagnosticName::of(&condition)))
                .with_primary_span(span)
                .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::UnsatisfiedTypeCondition, span))
                .with_note(DiagnosticNote::new(note)),
            );
        }

        Ok(diagnostics)
    }

    /// Returns the content types of the `Guarded` storage in a value of a type, in the order that they appear. What the
    /// value only borrows isn't in it.
    fn guarded_contents(&self, ty: TypeId, cancellation: &CancellationToken) -> Result<Vec<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let available = self.available_compiler_known_symbols();
        let mut contents = Vec::new();
        let mut visited = BTreeSet::new();
        let mut pending = vec![ty];

        while let Some(ty) = pending.pop() {
            if !visited.insert(ty) {
                continue;
            }

            match values.type_data(ty) {
                TypeData::Tuple(elements) => pending.extend(elements.iter().rev().copied()),
                TypeData::Array { element, .. }
                | TypeData::FlexibleArray(element)
                | TypeData::Slice(element)
                | TypeData::Nullable(element)
                | TypeData::OwnedIndirection { target: element, .. } => pending.push(*element),
                TypeData::Named { definition, substitution } => {
                    if let Some((field, content)) = self.memory_field(*definition, *substitution)? {
                        if field == MemoryField::Guarded {
                            contents.push(content);
                        }

                        pending.push(content);
                    } else if available.type_representation(values, ty).is_none()
                        && let Some(fields) = self.type_fields(*definition, *substitution, cancellation)?
                    {
                        pending.extend(fields.iter().rev().map(|field| field.ty));
                    }
                }
                _ => {}
            }
        }

        Ok(contents)
    }
}
