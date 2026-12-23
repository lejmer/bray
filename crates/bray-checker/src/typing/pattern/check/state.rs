use std::collections::{BTreeMap, BTreeSet};

use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundPattern, BoundPatternEntryKind, BoundPatternId, BoundPatternKind,
    BoundPatternTarget, BoundStructuredExpressionKind, CheckedExpressionTypes, CheckedPatterns, MatchCoverageEntry,
    PatternBindingTypeEntry, PatternCheckEntry, PatternProjection, PatternRefutability,
};
use bray_diagnostics::{Diagnostic, DiagnosticBag, DiagnosticResult};
use bray_symbols::{
    AnySymbolId, MemberLookupResult, NamedTypeSymbolId, StructFieldTypeQuery, TypeData, TypeId,
    UnionPayloadFieldTypeQuery, UnionVariantSymbolId,
};

use super::result::{effective_pattern_kind, pattern_mode_accepts_refutable, pattern_operation, pattern_refutability};
use crate::typing::expression::{TemplateResolution, resolve_type_template};
use crate::typing::pattern::input::{PatternCheckInput, PatternConstantEvidence};
use crate::typing::pattern::source::{PatternSource, PatternSourceKind, pattern_sources};
use crate::unit::assert_unit_inputs;
use crate::{
    CheckerOutcome, CheckerQueryError, CheckerQueryResult, CheckerRequestContext, CheckerSemanticQueryProvider,
    CheckerUnitView,
};

/// Checks every pattern of a unit, and whether each `match` covers its subject.
pub(crate) fn check_patterns<C>(
    request: CheckerUnitView<'_, C>,
    expression_types: &CheckedExpressionTypes,
    input: &PatternCheckInput,
) -> CheckerOutcome<CheckedPatterns, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<StructFieldTypeQuery>
        + CheckerSemanticQueryProvider<UnionPayloadFieldTypeQuery>
        + ?Sized,
{
    let sources = pattern_sources(request);

    let result = PatternChecker::new(request, expression_types, input).and_then(|mut checker| {
        checker.collect_subjects(&sources);
        checker.check_subjects()?;
        checker.check_matches()?;

        checker.finish()
    });

    match result {
        Ok(result) => CheckerOutcome::Complete(result),
        Err(error) => CheckerOutcome::from_query_error(error),
    }
}

/// Checks only the patterns that get their values from `sources`.
pub(crate) fn check_source_patterns<C>(
    request: CheckerUnitView<'_, C>,
    expression_types: &CheckedExpressionTypes,
    input: &PatternCheckInput,
    sources: &[PatternSource],
) -> CheckerQueryResult<CheckedPatterns, C::UpstreamError>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<StructFieldTypeQuery>
        + CheckerSemanticQueryProvider<UnionPayloadFieldTypeQuery>
        + ?Sized,
{
    let mut checker = PatternChecker::new(request, expression_types, input)?;

    checker.collect_subjects(sources);
    checker.check_subjects()?;

    checker.finish().map(|result| result.into_parts().0)
}

#[derive(Clone, Copy)]
pub(in crate::typing::pattern) struct PatternSubject {
    pub(in crate::typing::pattern) ty: TypeId,
    pub(in crate::typing::pattern) is_recovered: bool,
    pub(in crate::typing::pattern) trusted_variant: bool,
}

pub(super) struct PatternChildren {
    pub(super) patterns: BTreeMap<BoundPatternId, (PatternSubject, Option<PatternProjection>)>,
    pub(super) entries: Vec<(PatternSubject, Option<PatternProjection>)>,
    pub(super) is_recovered: bool,
}

pub(in crate::typing::pattern) fn available_dependency<T, Upstream>(
    result: CheckerQueryResult<T, Upstream>,
) -> Result<Option<T>, CheckerQueryError<Upstream>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(CheckerQueryError::Cancelled) => Ok(None),
        Err(CheckerQueryError::Upstream(error)) => Err(CheckerQueryError::Upstream(error)),
    }
}

pub(in crate::typing::pattern) struct PatternChecker<'view, 'input, C>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<StructFieldTypeQuery>
        + CheckerSemanticQueryProvider<UnionPayloadFieldTypeQuery>
        + ?Sized,
{
    pub(in crate::typing::pattern) request: CheckerUnitView<'view, C>,
    expression_types: &'view CheckedExpressionTypes,
    subject_types: BTreeMap<BoundPatternId, PatternSubject>,
    declared_patterns: BTreeMap<BoundPatternId, TypeId>,
    pub(in crate::typing::pattern) constant_patterns: &'input BTreeMap<BoundPatternId, PatternConstantEvidence>,
    pub(in crate::typing::pattern) constant_guards: &'input BTreeMap<BoundExpressionId, bray_symbols::ConstantValueId>,
    subjects: BTreeMap<BoundPatternId, PatternSubject>,
    non_binding_roots: BTreeSet<BoundPatternId>,
    pub(in crate::typing::pattern) patterns: BTreeMap<BoundPatternId, PatternCheckEntry>,
    pub(super) binding_types: BTreeMap<bray_symbols::LocalBindingSymbolId, PatternBindingTypeEntry>,
    pub(super) member_references: Vec<(BoundPatternId, AnySymbolId)>,
    pub(in crate::typing::pattern) matches: Vec<MatchCoverageEntry>,
    pub(in crate::typing::pattern) diagnostics: Vec<Diagnostic>,
    pub(super) error_type: TypeId,
}

impl<'view, 'input, C> PatternChecker<'view, 'input, C>
where
    C: CheckerRequestContext
        + CheckerSemanticQueryProvider<StructFieldTypeQuery>
        + CheckerSemanticQueryProvider<UnionPayloadFieldTypeQuery>
        + ?Sized,
{
    fn new(
        request: CheckerUnitView<'view, C>,
        expression_types: &'view CheckedExpressionTypes,
        input: &'input PatternCheckInput,
    ) -> Result<Self, CheckerQueryError<C::UpstreamError>> {
        assert_unit_inputs(
            request,
            [("expression types", (expression_types.unit(), expression_types.kind()))],
        );

        let error_type = request.semantic_values().intern_type(TypeData::Error).unwrap_or_else(|error| {
            panic!("The canonical semantic value store rejected a construction or lookup operation. in new: {error:?}")
        });

        let subject_types = input
            .subject_types()
            .iter()
            .map(|input| {
                (
                    input.pattern(),
                    PatternSubject {
                        ty: input.ty(),
                        is_recovered: input.is_recovered(),
                        trusted_variant: false,
                    },
                )
            })
            .collect();

        let mut diagnostics = DiagnosticBag::new();
        let mut declared_patterns = BTreeMap::new();

        for (&pattern, template) in input.declared_patterns() {
            if let TemplateResolution::Resolved(ty) = resolve_type_template(request, template, &mut diagnostics)? {
                declared_patterns.insert(pattern, ty);
            }
        }

        Ok(Self {
            request,
            expression_types,
            subject_types,
            declared_patterns,
            constant_patterns: input.constant_patterns(),
            constant_guards: input.constant_guards(),
            subjects: BTreeMap::new(),
            non_binding_roots: BTreeSet::new(),
            patterns: BTreeMap::new(),
            binding_types: BTreeMap::new(),
            member_references: Vec::new(),
            matches: Vec::new(),
            diagnostics: diagnostics.into_vec(),
            error_type,
        })
    }

    /// Finds out what each pattern gets matched against.
    fn collect_subjects(&mut self, sources: &[PatternSource]) {
        for source in sources {
            let subject = match source.kind {
                PatternSourceKind::Declared => self.declared_subject(*source),
                PatternSourceKind::Matched => self.expression_type(source.value),
                PatternSourceKind::Tested => {
                    self.non_binding_roots.insert(source.pattern);

                    self.expression_type(source.value)
                }
                PatternSourceKind::Selected(_) => self
                    .subject_types
                    .get(&source.pattern)
                    .copied()
                    .unwrap_or_else(|| self.recovered_subject()),
            };

            self.subjects.insert(source.pattern, subject);
        }
    }

    fn finish(self) -> CheckerQueryResult<DiagnosticResult<CheckedPatterns>, C::UpstreamError> {
        if self.request.is_cancelled() {
            return Err(CheckerQueryError::Cancelled);
        }

        Ok(DiagnosticResult::new(
            CheckedPatterns::new(
                self.request.view().unit(),
                self.request.view().kind(),
                self.patterns.into_values(),
                self.binding_types.into_values(),
                self.member_references,
                self.matches,
            ),
            DiagnosticBag::from(self.diagnostics),
        ))
    }

    fn declared_subject(&self, source: PatternSource) -> PatternSubject {
        let mut subject = self.expression_type(source.value);

        if let Some(declared) = self.declared_patterns.get(&source.pattern).copied() {
            let data = self.request.semantic_values().type_data(declared);

            if matches!(data, TypeData::Nullable(contained) if *contained == subject.ty) {
                subject.ty = declared;
            }
        }

        subject
    }

    pub(in crate::typing::pattern) fn expression_type(&self, expression: BoundExpressionId) -> PatternSubject {
        let Some(result) = self.expression_types.given_value(expression) else {
            panic!("pattern subject {expression:?} must have a checked expression type");
        };

        PatternSubject {
            ty: result.ty(),
            is_recovered: result.is_recovered(),
            trusted_variant: matches!(
                self.request.view().expression(expression),
                Some(BoundExpression::Structured(expression))
                    if expression.kind() == BoundStructuredExpressionKind::TrustBoundary
            ),
        }
    }

    fn check_subjects(&mut self) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let subjects = self
            .subjects
            .iter()
            .map(|(pattern, subject)| (*pattern, *subject))
            .collect::<Vec<_>>();

        for (pattern, subject) in subjects {
            if self.request.is_cancelled() {
                break;
            }

            self.check_pattern(pattern, subject, None, self.non_binding_roots.contains(&pattern))?;
        }

        Ok(())
    }

    fn check_pattern(
        &mut self,
        id: BoundPatternId,
        subject: PatternSubject,
        projection: Option<PatternProjection>,
        non_binding: bool,
    ) -> Result<PatternCheckEntry, CheckerQueryError<C::UpstreamError>> {
        if let Some(entry) = self.patterns.get(&id).copied() {
            return Ok(entry);
        }

        let Some(pattern) = self.request.view().pattern(id) else {
            panic!("bound node {:?} must belong to the committed tree and checked inputs", id);
        };

        let (matched_subject, type_data) = self.matched_subject(subject);

        let (target, is_ambiguous) = self.pattern_target(pattern, type_data)?;

        let target = match target {
            Some(BoundPatternTarget::Surface(AnySymbolId::UnionVariant(variant)))
                if !self.member_is_accessible(id, variant.into(), variant.into())? =>
            {
                None
            }
            target => target,
        };

        let kind = effective_pattern_kind(pattern, target);
        let only_union_variant = self.only_union_variant(type_data, target)?;

        let (predicate, literal_error) =
            match self.pattern_predicate(id, pattern, kind, target, matched_subject.ty, type_data)? {
                Ok(predicate) => (predicate, None),
                Err(error) => (None, Some(error)),
            };

        let mut compatible = self.pattern_is_compatible(id, pattern, kind, target, matched_subject.ty, type_data)?;

        if pattern.mode() == bray_bound_tree::BoundPatternMode::Scoped {
            compatible &= self.declared_patterns.get(&id).is_none_or(|declared| *declared == subject.ty);
        }

        if kind == BoundPatternKind::Literal {
            compatible &= predicate.is_some();
        }

        let tagless_variant_requires_fact = kind == BoundPatternKind::Variant
            && self.tagless_union(type_data)?
            && !matched_subject.trusted_variant
            && !only_union_variant;

        if tagless_variant_requires_fact {
            compatible = false;
        }

        let child_parent = if matches!(kind, BoundPatternKind::Grouped | BoundPatternKind::Alternative) {
            subject
        } else {
            matched_subject
        };

        let children = self.child_subjects(id, pattern, child_parent, target, type_data)?;

        let mut child_refutability = Vec::with_capacity(pattern.children().len());
        let mut child_recovered = false;

        for child in pattern.children().iter().copied() {
            let (subject, projection) = children
                .patterns
                .get(&child)
                .copied()
                .unwrap_or((self.recovered_subject(), None));

            let checked = self.check_pattern(child, subject, projection, non_binding)?;

            child_refutability.push(checked.refutability());
            child_recovered |= checked.is_recovered();
        }

        let forbidden_binding = non_binding
            && (kind == BoundPatternKind::Binding || pattern.entries().iter().any(|entry| entry.binding().is_some()));

        if forbidden_binding {
            if kind == BoundPatternKind::Binding {
                self.report_binding_in_test(id, pattern.bindings().first().copied())?;
            }

            for binding in pattern.entries().iter().filter_map(|entry| entry.binding()) {
                self.report_binding_in_test(id, Some(binding))?;
            }
        }

        let coherent =
            kind != BoundPatternKind::Alternative || child_recovered || self.check_alternative_bindings(id, pattern)?;

        let is_recovered = !coherent
            || forbidden_binding
            || subject.is_recovered
            || pattern.is_recovered()
            || pattern
                .entries()
                .iter()
                .any(|entry| entry.kind() == BoundPatternEntryKind::Recovered)
            || child_recovered
            || children.is_recovered
            || is_ambiguous
            || self.constant_pattern_is_recovered(id, target)
            || matches!(type_data, TypeData::Error)
            || !compatible;

        let operation = pattern_operation(pattern.mode(), is_recovered);

        if !is_ambiguous {
            self.record_bindings(pattern, subject, kind, operation, projection);
        }

        self.record_entry_bindings(pattern, operation, &children.entries);

        let shape_is_total = self.pattern_shape_is_total(
            kind,
            type_data,
            compatible,
            matched_subject.trusted_variant,
            only_union_variant,
        )?;

        let refutability = pattern_refutability(kind, &child_refutability, compatible, shape_is_total, is_recovered);

        if is_ambiguous {
            self.report_ambiguous_name(id, pattern)?;
        } else if tagless_variant_requires_fact {
            self.report_tagless_union_pattern(id)?;
        } else if let Some(error) = literal_error {
            self.report_literal(id, error, subject.ty)?;
        } else if !compatible && !matches!(type_data, TypeData::Error) {
            self.report_incompatible(id, subject.ty)?;
        } else if !pattern_mode_accepts_refutable(pattern.mode()) && refutability == PatternRefutability::Refutable {
            self.report_refutable(id, subject.ty)?;
        }

        let entry = PatternCheckEntry::new(id, subject.ty, operation, refutability, target)
            .with_test((!is_recovered).then_some(predicate).flatten())
            .with_projection(projection)
            .with_refinement((!is_recovered).then_some(predicate).flatten());

        self.patterns.insert(id, entry);

        Ok(entry)
    }

    fn matched_subject(&self, subject: PatternSubject) -> (PatternSubject, &'view TypeData) {
        let mut matched = subject;

        matched.ty = self.request.semantic_values().unborrowed_type(matched.ty);

        let data = self.request.semantic_values().type_data(matched.ty);

        (matched, data)
    }

    fn pattern_target(
        &self,
        pattern: &BoundPattern,
        subject: &TypeData,
    ) -> Result<(Option<BoundPatternTarget>, bool), CheckerQueryError<C::UpstreamError>> {
        let expected = self
            .expected_subject_variant(pattern, subject)?
            .map(|variant| BoundPatternTarget::Surface(variant.into()));

        if pattern.is_contextual_name() {
            return Ok(match (pattern.target(), expected) {
                (Some(first), Some(second)) if first != second => (None, true),
                (Some(target), Some(_)) | (Some(target), None) | (None, Some(target)) => (Some(target), false),
                (None, None) => (None, false),
            });
        }

        if let Some(target) = pattern.target()
            && !self.variant_target_conflicts_with_subject(target, subject)?
        {
            return Ok((Some(target), false));
        }

        if pattern.kind() != BoundPatternKind::Variant {
            return Ok((None, false));
        }

        Ok((expected, false))
    }

    fn expected_subject_variant(
        &self,
        pattern: &BoundPattern,
        subject: &TypeData,
    ) -> Result<Option<UnionVariantSymbolId>, CheckerQueryError<C::UpstreamError>> {
        let (TypeData::Named { definition: NamedTypeSymbolId::Union(union), .. }, Some(name)) =
            (subject, pattern.name())
        else {
            return Ok(None);
        };

        let lookup = available_dependency(self.request.lookup_member((*union).into(), name.as_str()))?
            .unwrap_or(MemberLookupResult::NotFound);

        let MemberLookupResult::Found(AnySymbolId::UnionVariant(variant)) = lookup else {
            return Ok(None);
        };

        Ok(Some(variant))
    }

    fn variant_target_conflicts_with_subject(
        &self,
        target: BoundPatternTarget,
        subject: &TypeData,
    ) -> Result<bool, CheckerQueryError<C::UpstreamError>> {
        let (
            BoundPatternTarget::Surface(AnySymbolId::UnionVariant(variant)),
            TypeData::Named { definition: NamedTypeSymbolId::Union(union), .. },
        ) = (target, subject)
        else {
            return Ok(false);
        };

        Ok(available_dependency(self.request.union_variant(variant))?
            .flatten()
            .is_none_or(|record| record.union() != *union))
    }
}
