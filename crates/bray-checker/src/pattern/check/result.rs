use bray_bound_tree::{
    BoundPattern, BoundPatternId, BoundPatternKind, BoundPatternMode, BoundPatternTarget, PatternBindingTypeEntry,
    PatternLiteralPredicate, PatternOperation, PatternPredicate, PatternProjection, PatternRefutability,
};
use bray_diagnostics::{
    Diagnostic, DiagnosticArg, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind, DiagnosticNote,
    DiagnosticNoteKind, SeverityKind,
};
use bray_symbols::{
    AnySymbolId, ConstantValueData, NamedTypeSymbolId, StructFieldTypeQuery, SymbolOrdinal, TypeData, TypeId,
    UnionPayloadFieldTypeQuery,
};

use super::state::{PatternChecker, PatternSubject, available_dependency};
use crate::constant::{
    ConstantLiteralError, check_byte_string_literal, check_constant_literal, literal_diagnostic_kind,
};
use crate::diagnostic::{diagnostic_id, pattern_span};
use crate::representation::type_representation;
use crate::type_check::diagnostic_type;
use crate::{CheckerQueryError, CheckerRequestContext, CheckerSemanticQueryProvider};

impl<C> PatternChecker<'_, '_, C>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<StructFieldTypeQuery>
        + CheckerSemanticQueryProvider<UnionPayloadFieldTypeQuery>
        + ?Sized,
{
    pub(super) fn pattern_shape_is_total(
        &self,
        pattern: &BoundPattern,
        kind: BoundPatternKind,
        subject: &TypeData,
        compatible: bool,
        trusted_variant: bool,
        only_union_variant: bool,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        if !compatible {
            return Ok(false);
        }

        let is_total = match (kind, subject) {
            (BoundPatternKind::Product | BoundPatternKind::Tuple, _) => true,
            (BoundPatternKind::Array, TypeData::Array { .. }) => true,
            (BoundPatternKind::Array, TypeData::Slice(_)) => {
                pattern.entries().len() == 1 && pattern.entries()[0].is_remaining()
            }
            (BoundPatternKind::Variant, TypeData::Named { definition: NamedTypeSymbolId::Union(_), .. }) => {
                trusted_variant && self.tagless_union(subject)? || only_union_variant
            }
            _ => false,
        };

        Ok(is_total)
    }

    pub(super) fn only_union_variant(
        &self,
        subject: &TypeData,
        target: Option<BoundPatternTarget>,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        let (
            TypeData::Named { definition: NamedTypeSymbolId::Union(union), .. },
            Some(BoundPatternTarget::Surface(AnySymbolId::UnionVariant(variant))),
        ) = (subject, target)
        else {
            return Ok(false);
        };

        Ok(available_dependency(self.request.union(*union))?
            .flatten()
            .is_some_and(|record| record.variants() == [variant]))
    }

    pub(super) fn tagless_union(&self, subject: &TypeData) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        let TypeData::Named { definition: NamedTypeSymbolId::Union(union), .. } = subject else {
            return Ok(false);
        };

        Ok(
            available_dependency(self.request.declared_type_representation((*union).into()))?
                .is_some_and(|representation| representation.value().is_tagless_union()),
        )
    }

    pub(super) fn pattern_predicate(
        &self,
        id: BoundPatternId,
        pattern: &BoundPattern,
        kind: BoundPatternKind,
        target: Option<BoundPatternTarget>,
        input_type: TypeId,
        subject: &TypeData,
    ) -> Result<Result<Option<PatternPredicate>, ConstantLiteralError>, CheckerQueryError<C::UpstreamError>> {
        let predicate = match (kind, subject) {
            (BoundPatternKind::Literal, _) => {
                return Ok(self
                    .literal_predicate(pattern, input_type)?
                    .map(|predicate| predicate.map(PatternPredicate::Literal)));
            }
            (BoundPatternKind::Path, _) => self
                .constant_patterns
                .get(&id)
                .map(|evidence| evidence.term())
                .map(PatternPredicate::Constant),
            (BoundPatternKind::NullableAbsent, TypeData::Nullable(_)) => Some(PatternPredicate::NullableAbsent),
            (BoundPatternKind::NullablePresent, TypeData::Nullable(_)) => Some(PatternPredicate::NullablePresent),
            (BoundPatternKind::Variant, TypeData::Named { definition: NamedTypeSymbolId::Union(_), .. }) => {
                match target {
                    Some(BoundPatternTarget::Surface(AnySymbolId::UnionVariant(variant))) => {
                        (!self.tagless_union(subject)?).then_some(PatternPredicate::ActiveUnionVariant(variant))
                    }
                    _ => None,
                }
            }
            (
                BoundPatternKind::Product,
                TypeData::Named {
                    definition: NamedTypeSymbolId::Struct(structure), ..
                },
            ) => Some(PatternPredicate::ProductShape(*structure)),
            (BoundPatternKind::Tuple, TypeData::Tuple(elements)) => {
                Some(PatternPredicate::TupleShape(length_u32(elements.len())))
            }
            (BoundPatternKind::Array, TypeData::Array { length, .. }) => self
                .fixed_array_length(*length)?
                .map(|length| PatternPredicate::ArrayShape(length_u32(length))),
            (BoundPatternKind::Box, TypeData::OwnedIndirection { .. }) => Some(PatternPredicate::OwnedTarget),
            _ => None,
        };

        Ok(Ok(predicate))
    }

    /// Checks a literal pattern against its subject type, with the literal's own failure when it does not fit.
    fn literal_predicate(
        &self,
        pattern: &BoundPattern,
        input_type: TypeId,
    ) -> Result<Result<Option<PatternLiteralPredicate>, ConstantLiteralError>, CheckerQueryError<C::UpstreamError>>
    {
        let Some(literal) = pattern.literal() else {
            return Ok(Ok(None));
        };

        let source = self.request.source(pattern.origin().source_anchor());

        let Some(spelling) = source.text_for_range(literal.range()) else {
            panic!(
                "A bound anchor does not cover a valid UTF-8 range in its source revision. in literal_predicate, span: {:?}",
                bray_source::SourceSpan::new(source.span().source_id(), literal.range())
            );
        };

        let value = if literal.kind() == bray_bound_tree::BoundLiteralKind::ByteString {
            check_byte_string_literal(self.request.semantic_values(), input_type, spelling).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in literal_predicate: {error:?}"))
        } else {
            let Some(representation) = type_representation(self.request, input_type) else {
                return Ok(Ok(None));
            };

            check_constant_literal(literal.kind(), spelling, representation, || {
                self.request.selected_target().machine().pointer_width_bits()
            })
        };

        let value = match value {
            Ok(value) => value,
            // A literal of the wrong category or shape is better described as a pattern incompatible with its subject.
            Err(ConstantLiteralError::Invalid) => return Ok(Ok(None)),
            Err(error) => return Ok(Err(error)),
        };

        let value = self
            .request
            .semantic_values()
            .intern_constant_value(ConstantValueData::new(input_type, value)).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in literal_predicate: {error:?}"));

        Ok(Ok(Some(PatternLiteralPredicate::new(literal, value))))
    }

    /// Reports a literal pattern whose literal does not fit the subject type, in place of a generic incompatibility.
    pub(super) fn report_literal(
        &mut self,
        pattern: BoundPatternId,
        error: ConstantLiteralError,
        actual: TypeId,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let span = pattern_span(self.request, pattern);

        let diagnostic = Diagnostic::new(
            diagnostic_id(self.diagnostics.len()),
            literal_diagnostic_kind(error),
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::PatternFailure, span));

        let diagnostic = match error {
            ConstantLiteralError::Invalid => unreachable!("an invalid literal pattern is reported as incompatible"),
            ConstantLiteralError::NotRepresentable => {
                diagnostic.with_arg(DiagnosticArg::actual_type(diagnostic_type(self.request, actual)?))
            }
            ConstantLiteralError::SizeLimitExceeded { actual, maximum } => diagnostic
                .with_arg(DiagnosticArg::actual_count(actual))
                .with_arg(DiagnosticArg::maximum_count(maximum))
                .with_note(DiagnosticNote::new(DiagnosticNoteKind::ConstantEvaluationMustFitLimits)),
        };

        self.diagnostics.push(diagnostic);

        Ok(())
    }

    pub(super) fn record_bindings(
        &mut self,
        pattern: &BoundPattern,
        subject: PatternSubject,
        kind: BoundPatternKind,
        operation: PatternOperation,
        projection: Option<PatternProjection>,
    ) {
        if kind != BoundPatternKind::Binding {
            return;
        }

        for binding in pattern.bindings() {
            self.binding_types.insert(
                *binding,
                PatternBindingTypeEntry::new(
                    *binding,
                    subject.ty,
                    operation,
                    subject.is_recovered || operation == PatternOperation::Recovered,
                )
                .with_projection(projection),
            );
        }
    }

    pub(super) fn record_entry_bindings(
        &mut self,
        pattern: &BoundPattern,
        operation: PatternOperation,
        subjects: &[(PatternSubject, Option<PatternProjection>)],
    ) {
        for (entry, (subject, projection)) in pattern
            .entries()
            .iter()
            .filter(|entry| !entry.is_remaining())
            .zip(subjects.iter().copied())
        {
            let Some(binding) = entry.binding() else {
                continue;
            };

            self.binding_types.insert(
                binding,
                PatternBindingTypeEntry::new(
                    binding,
                    subject.ty,
                    operation,
                    subject.is_recovered || operation == PatternOperation::Recovered,
                )
                .with_projection(projection),
            );
        }
    }

    pub(super) fn report_incompatible(
        &mut self,
        pattern: BoundPatternId,
        actual: TypeId,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let actual = diagnostic_type(self.request, actual)?;
        let span = pattern_span(self.request, pattern);

        self.diagnostics.push(
            Diagnostic::new(
                diagnostic_id(self.diagnostics.len()),
                DiagnosticKind::CheckingIncompatiblePattern,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::PatternFailure, span))
            .with_arg(DiagnosticArg::actual_type(actual)),
        );

        Ok(())
    }

    pub(super) fn report_tagless_union_pattern(
        &mut self,
        pattern: BoundPatternId,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let span = pattern_span(self.request, pattern);

        self.diagnostics.push(
            Diagnostic::new(
                diagnostic_id(self.diagnostics.len()),
                DiagnosticKind::CheckingTaglessUnionPatternRequiresVariant,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::PatternFailure, span)),
        );

        Ok(())
    }

    pub(super) fn report_binding_in_test(
        &mut self,
        id: BoundPatternId,
        pattern: &BoundPattern,
        binding: Option<bray_symbols::LocalBindingSymbolId>,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let span = match binding.and_then(|binding| self.request.unit().local_symbols().syntax_anchor(binding.into())) {
            Some(syntax) => self
                .request
                .source(bray_bound_tree::BoundSourceAnchor::new(
                    syntax,
                    pattern.origin().source_anchor().source_version(),
                ))
                .span(),
            None => pattern_span(self.request, id),
        };

        self.diagnostics.push(
            Diagnostic::new(
                diagnostic_id(self.diagnostics.len()),
                DiagnosticKind::CheckingBindingInPatternTest,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::PatternFailure, span))
            .with_note(DiagnosticNote::new(DiagnosticNoteKind::PatternTestMustNotBind)),
        );

        Ok(())
    }

    pub(super) fn report_refutable(
        &mut self,
        pattern: BoundPatternId,
        actual: TypeId,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let actual = diagnostic_type(self.request, actual)?;
        let span = pattern_span(self.request, pattern);

        self.diagnostics.push(
            Diagnostic::new(
                diagnostic_id(self.diagnostics.len()),
                DiagnosticKind::CheckingRefutablePattern,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::PatternFailure, span))
            .with_arg(DiagnosticArg::actual_type(actual))
            .with_note(DiagnosticNote::new(
                DiagnosticNoteKind::RefutablePatternRequiresConditionalContext,
            )),
        );

        Ok(())
    }

    pub(super) fn report_ambiguous_name(
        &mut self,
        pattern: BoundPatternId,
        source: &BoundPattern,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let span = pattern_span(self.request, pattern);

        let name = source
            .name()
            .unwrap_or_else(|| panic!("ambiguous pattern {pattern:?} must retain its name"));

        self.diagnostics.push(
            Diagnostic::new(
                diagnostic_id(self.diagnostics.len()),
                DiagnosticKind::BindingAmbiguousName,
                SeverityKind::Error,
            )
            .with_primary_span(span)
            .with_arg(DiagnosticArg::referenced_name(bray_diagnostics::DiagnosticName::of(name))),
        );

        Ok(())
    }
}

pub(super) fn pattern_refutability(
    kind: BoundPatternKind,
    children: &[PatternRefutability],
    is_compatible: bool,
    shape_is_total: bool,
    is_recovered: bool,
) -> PatternRefutability {
    match kind {
        BoundPatternKind::Error => PatternRefutability::Recovered,
        _ if is_recovered => PatternRefutability::Recovered,
        BoundPatternKind::Binding | BoundPatternKind::Discard | BoundPatternKind::Remaining => {
            PatternRefutability::Irrefutable
        }
        BoundPatternKind::Product | BoundPatternKind::Tuple | BoundPatternKind::Array | BoundPatternKind::Variant => {
            if is_compatible
                && shape_is_total
                && children.iter().all(|child| *child == PatternRefutability::Irrefutable)
            {
                PatternRefutability::Irrefutable
            } else {
                PatternRefutability::Refutable
            }
        }
        BoundPatternKind::Grouped | BoundPatternKind::Box => {
            if children.iter().all(|child| *child == PatternRefutability::Irrefutable) {
                PatternRefutability::Irrefutable
            } else {
                PatternRefutability::Refutable
            }
        }
        BoundPatternKind::Alternative
        | BoundPatternKind::Literal
        | BoundPatternKind::NullableAbsent
        | BoundPatternKind::NullablePresent
        | BoundPatternKind::Path => PatternRefutability::Refutable,
    }
}

pub(super) const fn pattern_operation(mode: BoundPatternMode, is_recovered: bool) -> PatternOperation {
    if is_recovered {
        return PatternOperation::Recovered;
    }

    match mode {
        BoundPatternMode::Declaration | BoundPatternMode::Assignment => PatternOperation::Consume,
        BoundPatternMode::MatchObserve | BoundPatternMode::Scoped => PatternOperation::Observe,
        BoundPatternMode::MatchConsume => PatternOperation::Consume,
    }
}

pub(super) const fn pattern_mode_accepts_refutable(mode: BoundPatternMode) -> bool {
    matches!(mode, BoundPatternMode::MatchObserve | BoundPatternMode::MatchConsume)
}

pub(super) fn symbol_ordinal(position: usize) -> SymbolOrdinal {
    SymbolOrdinal::new(length_u32(position))
}

fn length_u32(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

pub(in crate::pattern) fn effective_pattern_kind(
    pattern: &BoundPattern,
    target: Option<BoundPatternTarget>,
) -> BoundPatternKind {
    if matches!(target, Some(BoundPatternTarget::Surface(AnySymbolId::UnionVariant(_)))) {
        BoundPatternKind::Variant
    } else {
        pattern.kind()
    }
}
