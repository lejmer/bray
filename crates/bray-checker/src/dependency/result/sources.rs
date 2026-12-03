use crate::{CheckerQueryError, CheckerRequestContext};
use bray_bound_tree::{
    BoundExpression, BoundExpressionId, BoundReferenceTarget, BoundStructuredExpressionKind,
};
use bray_symbols::{
    AnyLocalSymbolId, DependencyProjection, DependencyRequirement, DependencyRequirementKind,
    DependencySubject, DependencySubjectRoot,
};
use std::collections::BTreeSet;

use super::core::Transfer;
use crate::dependency::projection::{binding_projection, pattern_projection};

// Unknown indexes retain the owning aggregate, as in assignment inference. Keep that
// boundary until publishing the portable subject so later payload projections cannot
// be mistaken for projections directly from the aggregate.
pub(super) type SourcePath = (DependencySubject, bool);

impl<C: CheckerRequestContext + ?Sized> Transfer<'_, '_, C> {
    pub(super) fn borrows_evaluation_storage(&self, mut expression: BoundExpressionId) -> bool {
        loop {
            match self.request.view().expression(expression) {
                Some(BoundExpression::Name(name)) => {
                    return matches!(name.target(), BoundReferenceTarget::Local(_));
                }
                Some(BoundExpression::Literal(_)) => return false,
                Some(BoundExpression::MemberAccess(member)) => expression = member.receiver(),
                Some(BoundExpression::TraitQualifiedMember(member)) => {
                    expression = member.receiver()
                }
                Some(BoundExpression::Structured(value)) => {
                    let Some(operand) = value.operands().first() else {
                        return true;
                    };

                    expression = *operand;
                }
                _ => return true,
            }
        }
    }

    pub(super) fn reborrowed_receiver(
        &self,
        mut expression: BoundExpressionId,
    ) -> Option<BoundExpressionId> {
        loop {
            if let Some(BoundExpression::Name(name)) = self.request.view().expression(expression)
                && let BoundReferenceTarget::Surface(bray_symbols::AnySymbolId::ReceiverParameter(receiver)) = name.target()
                && matches!(
                    self.storage.binding(bray_bound_tree::StorageBindingTarget::Receiver(receiver)),
                    Some(bray_bound_tree::StorageBinding::Access(_))
                )
            {
                // Implicit self has the reached Self type. Its checked entry binding
                // distinguishes a shared or mutable loan from a consuming receiver.
                return Some(expression);
            }

            let receiver = match self.request.view().expression(expression) {
                Some(BoundExpression::Name(name)) => match name.target() {
                    BoundReferenceTarget::Local(AnyLocalSymbolId::Binding(binding)) => {
                        self.state.borrowed_bindings.get(&binding).copied()
                    }
                    _ => None,
                },
                Some(BoundExpression::PatternReference(reference)) => self
                    .state
                    .borrowed_bindings
                    .get(&reference.binding())
                    .copied(),
                Some(BoundExpression::MemberAccess(member)) => Some(member.receiver()),
                Some(BoundExpression::TraitQualifiedMember(member)) => Some(member.receiver()),
                Some(BoundExpression::Structured(value))
                    if matches!(
                        value.kind(),
                        BoundStructuredExpressionKind::ElementIndex
                            | BoundStructuredExpressionKind::SliceIndex
                            | BoundStructuredExpressionKind::NullablePropagation
                    ) =>
                {
                    value.operands().first().copied()
                }
                _ => None,
            };

            let receiver = receiver?;

            let ty = self.types.expression(receiver).unwrap_or_else(|| {
                panic!("checked scoped receiver {receiver:?} must retain its expression type")
            });

            let ty = self.request.semantic_values().type_data(ty.ty());

            if matches!(ty, bray_symbols::TypeData::Borrow { .. }) {
                // Reborrowing a reached value retains the existing borrow, not the slot storing it.
                return Some(receiver);
            }

            expression = receiver;
        }
    }

    pub(super) fn borrowed_values(
        &self,
        operand: BoundExpressionId,
        path: &[DependencyProjection],
    ) -> BTreeSet<DependencyRequirement> {
        let reborrowed = self.reborrowed_receiver(operand);

        // A reborrow reaches part of an existing reference's referent. It retains what
        // that reference retains, not the value stored at the reached field.
        if let Some(reference) = reborrowed
            && reference != operand
            && let Some(sources) = self.state.sources.get(&reference).filter(|sources| !sources.is_empty())
        {
            return sources
                .iter()
                .map(|source| DependencyRequirement::direct(
                    source_subject(source, []),
                    DependencyRequirementKind::ValueDependencies,
                ))
                .collect();
        }

        let kind = if reborrowed.is_some() {
            DependencyRequirementKind::ValueDependencies
        } else {
            DependencyRequirementKind::StorageAlive
        };

        let mut sources = self
            .state
            .sources
            .get(&operand)
            .cloned()
            .unwrap_or_default();

        if sources.is_empty()
            && let Some(receiver) = reborrowed
        {
            return self.projected_values(receiver, path);
        }

        if sources.is_empty() && self.borrows_evaluation_storage(operand) {
            sources.insert((
                DependencySubject::root(DependencySubjectRoot::EvaluationStorage),
                true,
            ));
        }

        sources
            .into_iter()
            .map(|source| {
                DependencyRequirement::direct(source_subject(&source, path.iter().copied()), kind)
            })
            .collect()
    }

    pub(super) fn bind_pattern(
        &mut self,
        root: bray_bound_tree::BoundPatternId,
        expression: BoundExpressionId,
        values: BTreeSet<DependencyRequirement>,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        self.bind_pattern_values(
            root,
            Some(expression),
            self.state
                .sources
                .get(&expression)
                .cloned()
                .unwrap_or_default(),
            values,
        )
    }

    pub(super) fn bind_pattern_values(
        &mut self,
        root: bray_bound_tree::BoundPatternId,
        expression: Option<BoundExpressionId>,
        sources: BTreeSet<SourcePath>,
        values: BTreeSet<DependencyRequirement>,
    ) -> Result<(), CheckerQueryError<C::UpstreamError>> {
        let mut pending = vec![(root, sources, Vec::new())];

        while let Some((id, mut sources, mut path)) = pending.pop() {
            let pattern = self.request.unit().tree().pattern(id).unwrap_or_else(|| {
                panic!("bound pattern {id:?} must exist for its checked binding")
            });

            let checked = self
                .patterns
                .pattern(id)
                .unwrap_or_else(|| panic!("bound pattern {id:?} must retain its checked pattern"));

            if let Some(projection) = checked.projection().and_then(pattern_projection) {
                sources = project_subjects(&sources, projection);
                path.push(projection);
            }

            for binding in checked.bindings(pattern) {
                let binding_type = self.patterns.binding_type(binding).unwrap_or_else(|| {
                    panic!(
                        "checked binding {binding:?} must retain its type and ownership operation"
                    )
                });

                let observes = matches!(
                    binding_type.operation(),
                    bray_bound_tree::PatternOperation::Observe
                        | bray_bound_tree::PatternOperation::SharedBorrow
                        | bray_bound_tree::PatternOperation::MutableBorrow
                );

                if observes && let Some(expression) = expression {
                    let ty = self.types.expression(expression).unwrap_or_else(|| {
                        panic!(
                            "checked scoped receiver {expression:?} must retain its expression type"
                        )
                    });

                    let receiver = if matches!(
                        self.request.semantic_values().type_data(ty.ty()),
                        bray_symbols::TypeData::Borrow { .. }
                    ) {
                        Some(expression)
                    } else {
                        self.reborrowed_receiver(expression)
                    };

                    if let Some(receiver) = receiver {
                        // An observed payload reborrows the reached input, not the local slot
                        // storing the intermediate slice or nullable pattern binding.
                        self.state.borrowed_bindings.insert(binding, receiver);
                    }
                }

                let projection =
                    binding_projection(pattern, binding_type).and_then(pattern_projection);

                let binding_path = path.iter().copied().chain(projection).collect::<Vec<_>>();

                let projected_values = expression
                    .filter(|_| !binding_path.is_empty())
                    .map(|expression| {
                        if observes {
                            Ok(self.projected_values(expression, &binding_path))
                        } else {
                            self.copied_values(expression, &binding_path)
                        }
                    }).transpose()?;

                let binding_values = projected_values.as_ref().unwrap_or(&values);

                // Each binding owns its inferred requirements while sibling projections advance.
                let binding_sources = match projection {
                    Some(projection) => project_subjects(&sources, projection),
                    None => sources.clone(),
                };

                if observes {
                    super::state::assign(
                        &mut self.state.local_sources,
                        binding,
                        binding_sources.clone(),
                    );
                }

                let requirements = binding_sources.into_iter().map(|subject| {
                    DependencyRequirement::direct(
                        source_subject(&subject, []),
                        DependencyRequirementKind::ValueDependencies,
                    )
                });

                super::state::assign(
                    &mut self.state.locals,
                    binding,
                    requirements.chain(binding_values.iter().cloned()).collect(),
                );
            }

            // Sibling patterns independently retain the parent source set and projection.
            pending.extend(
                pattern
                    .children()
                    .iter()
                    .map(|child| (*child, sources.clone(), path.clone())),
            );
        }

        Ok(())
    }

    pub(super) fn expression_sources(
        &self,
        id: BoundExpressionId,
        expression: &BoundExpression,
    ) -> BTreeSet<SourcePath> {
        if let Some(bray_bound_tree::SemanticSelection::StaticReference(selection)) =
            self.selections.expression(id)
        {
            let declaration = selection.template().declaration();

            let root =
                *self.request.static_dependencies().get(&declaration).expect(
                    "selected static reference must retain its established storage duration",
                );

            return BTreeSet::from([(DependencySubject::root(root), true)]);
        }

        if let Some(bray_bound_tree::SemanticSelection::Propagation(selection)) =
            self.selections.expression(id)
            && let BoundExpression::Structured(operation) = expression
        {
            let operand = *operation
                .operands()
                .first()
                .expect("checked propagation retains its operand");

            let projection = selection
                .success()
                .map_or(DependencyProjection::NullableValue, |(variant, field)| {
                    DependencyProjection::UnionPayloadField { variant, field }
                });

            return self.projected_sources(operand, Some(projection));
        }

        match expression {
            BoundExpression::Name(name) => {
                if let Some(root) = crate::dependency::parameter_root(self.request, name.target()) {
                    BTreeSet::from([(DependencySubject::root(root), true)])
                } else if let BoundReferenceTarget::Local(AnyLocalSymbolId::Binding(binding)) =
                    name.target()
                {
                    self.state
                        .local_sources
                        .get(&binding)
                        .into_iter()
                        .flatten()
                        .cloned()
                        .collect()
                } else {
                    BTreeSet::new()
                }
            }
            BoundExpression::MemberAccess(member) => self.project_sources(member.receiver(), id),
            BoundExpression::Call(_) => self.inputs.borrowed.get(&id)
                .into_iter()
                .flatten()
                .flat_map(|(argument, path)| {
                    self.state.sources.get(argument).into_iter().flatten()
                        .map(|source| project_source(source, path.iter().copied().map(Some)))
                })
                .collect(),
            BoundExpression::PatternReference(reference) => self
                .state
                .local_sources
                .get(&reference.binding())
                .into_iter()
                .flatten()
                .cloned()
                .collect(),
            BoundExpression::TraitQualifiedMember(member) => {
                self.project_sources(member.receiver(), id)
            }
            BoundExpression::Structured(value)
                if value.kind() == BoundStructuredExpressionKind::ElementIndex =>
            {
                value
                    .operands()
                    .first()
                    .into_iter()
                    .flat_map(|operand| self.state.sources.get(operand).into_iter().flatten())
                    .map(|source| project_source(source, [None]))
                    .collect()
            }
            BoundExpression::Structured(value)
                if matches!(
                    value.kind(),
                    BoundStructuredExpressionKind::Borrow
                        | BoundStructuredExpressionKind::SliceIndex
                ) =>
            {
                value
                    .operands()
                    .first()
                    .and_then(|operand| self.state.sources.get(operand))
                    .cloned()
                    .unwrap_or_default()
            }
            _ => BTreeSet::new(),
        }
    }

    fn project_sources(
        &self,
        receiver: BoundExpressionId,
        expression: BoundExpressionId,
    ) -> BTreeSet<SourcePath> {
        let projection = crate::dependency::assignment::member_projection(
            self.request.unit(),
            self.selections,
            expression,
        );

        self.projected_sources(receiver, projection)
    }

    fn projected_sources(
        &self,
        receiver: BoundExpressionId,
        projection: Option<DependencyProjection>,
    ) -> BTreeSet<SourcePath> {
        if let Some(projection) = projection {
            let path = [projection];

            let (value, remaining) = self.inputs.project(receiver, &path);

            if remaining.is_empty() {
                return self.state.sources.get(&value).cloned().unwrap_or_default();
            }
        }

        self.state
            .sources
            .get(&receiver)
            .into_iter()
            .flatten()
            .map(|source| project_source(source, projection.map(Some)))
            .collect()
    }

    pub(super) fn projected_values(
        &self,
        value: BoundExpressionId,
        path: &[bray_symbols::DependencyProjection],
    ) -> BTreeSet<DependencyRequirement> {
        let mut requirements = BTreeSet::new();
        let mut pending = vec![(value, path.to_vec())];
        let mut visited = BTreeSet::new();

        while let Some((value, path)) = pending.pop() {
            let path = normalized_subject(DependencySubjectRoot::Result, path);
            let path = path.projections();

            if !visited.insert((value, path.to_vec())) {
                continue;
            }

            if !path.is_empty() {
                pending.extend(
                    self.inputs
                        .writes
                        .values(value)
                        .filter_map(|write| write.project(path)),
                );
            }

            let (value, path) = self.inputs.project(value, path);

            let sources = self.state.sources.get(&value);

            if path.is_empty() || sources.is_none_or(BTreeSet::is_empty) {
                requirements.extend(
                    self.state
                        .values
                        .get(&(value).into())
                        .into_iter()
                        .flatten()
                        .cloned(),
                );

                continue;
            }

            requirements.extend(sources.into_iter().flatten().map(|source| {
                DependencyRequirement::direct(
                    source_subject(source, path.iter().copied()),
                    DependencyRequirementKind::ValueDependencies,
                )
            }));
        }

        requirements
    }
}

fn project_subjects(
    sources: &BTreeSet<SourcePath>,
    projection: DependencyProjection,
) -> BTreeSet<SourcePath> {
    sources
        .iter()
        .map(|source| project_source(source, [Some(projection)]))
        .collect()
}

pub(super) fn source_subject(
    source: &SourcePath,
    projections: impl IntoIterator<Item = DependencyProjection>,
) -> DependencySubject {
    project_source(source, projections.into_iter().map(Some)).0
}

fn project_source(
    source: &SourcePath,
    projections: impl IntoIterator<Item = Option<DependencyProjection>>,
) -> SourcePath {
    if !source.1 {
        return source.clone();
    }

    source_path(
        source.0.subject_root(),
        source
            .0
            .projections()
            .iter()
            .copied()
            .map(Some)
            .chain(projections),
    )
}

pub(in crate::dependency) fn normalized_subject(
    root: bray_symbols::DependencySubjectRoot,
    projections: impl IntoIterator<Item = DependencyProjection>,
) -> DependencySubject {
    source_path(root, projections.into_iter().map(Some)).0
}

fn source_path(
    root: DependencySubjectRoot,
    projections: impl IntoIterator<Item = Option<DependencyProjection>>,
) -> SourcePath {
    let mut path = Vec::new();
    let mut exact = true;

    for projection in projections {
        let Some(projection) = projection else {
            exact = false;
            break;
        };

        // A recursive field traversal retains the first repeated field's complete value contract.
        // This includes its nested dependencies and gives inference a finite set of storage paths.
        if matches!(
            projection,
            DependencyProjection::ProductField(_) | DependencyProjection::UnionPayloadField { .. }
        ) && let Some(index) = path.iter().position(|existing| *existing == projection)
        {
            path.truncate(index + 1);
            exact = false;
            break;
        }

        path.push(projection);
    }

    (DependencySubject::new(root, path), exact)
}
