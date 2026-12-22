use super::super::{ExecutionCondition, ExecutionConditionKind as K};
use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use std::sync::Arc;

impl ExecutionCondition {
    pub(crate) fn predicate(
        predicate: bray_symbols::PredicateDefinitionSymbolId,
        substitution: bray_symbols::GenericSubstitutionId,
        mut arguments: Vec<Self>,
    ) -> Self {
        for argument in &mut arguments {
            *argument = argument.predicate_observation();
        }

        for argument in &arguments {
            if argument.contains_unknown() {
                return ExecutionCondition::unknown();
            }
        }

        ExecutionCondition::new(K::Predicate(predicate, substitution, arguments.into()))
    }

    /// Canonicalizes the reached observation shared by predicates and their preservation checks.
    pub(crate) fn predicate_observation(&self) -> Self {
        // A by-value predicate observes copied data. A borrowed argument
        // retains its storage context even when the contents are equal.
        let mut argument = self.copied_value().clone();

        if let K::Present(payload) = argument.kind() {
            // Predicate arguments name the nullable value. Structural visitors
            // separately retain its explicit initialized payload snapshot.
            argument = payload.as_ref().clone().present();
        }

        if let K::Observation { owner, contents, kind: ObservationKind::Reference } = argument.kind() {
            let reached = contents
                .storage_contents()
                .and_then(|(context, data)| (context == data.owner_identity()).then_some(data));

            if let Some(reached) = reached {
                argument = Self::reference_value(owner.as_ref().clone(), reached.clone());
            }
        }

        if let K::Observation { contents, kind: ObservationKind::Reference, .. } = argument.kind()
            && (contents.ownership_identity().is_some_and(|(is_borrowed, _)| !is_borrowed)
                || contents.is_reference_computation())
        {
            // Retain the actual referent or checked reference computation.
            argument = contents.as_ref().clone().borrowed();
        }

        argument
    }

    pub(super) fn is_reference_computation(&self) -> bool {
        let mut value = self;

        while let K::Projection(_, parent) = value.kind() {
            value = parent;
        }

        matches!(value.kind(), K::Call(_, _, _, _, Some(returned)) if returned.is_reference)
    }

    pub(crate) fn project(self, projection: bray_bound_tree::StorageProjection) -> Self {
        use bray_bound_tree::StorageProjection;

        if projection == StorageProjection::AddressTarget {
            return self.into_referent();
        }

        if let K::Repeated(element) = self.kind()
            && matches!(
                projection,
                StorageProjection::ElementFromStart(_) | StorageProjection::ElementFromEnd(_)
            )
        {
            return element.as_ref().clone();
        }

        // Only a literal says which type an index has, so an element after an unknown start keeps its position.
        if let (K::Slice { sequence, start, .. }, StorageProjection::ElementFromStart(position)) =
            (self.kind(), projection)
        {
            let Some(start) = start else {
                return sequence.as_ref().clone().project(projection);
            };

            if let Some(index) = start.position_after(position) {
                return sequence.as_ref().clone().element(index);
            }
        }

        if let (K::Constructed(_, fields), StorageProjection::ElementFromEnd(index)) = (self.kind(), projection) {
            let Some(index) = u32::try_from(fields.len())
                .ok()
                .and_then(|length| length.checked_sub(index.raw() + 1))
            else {
                return ExecutionCondition::unknown();
            };

            return self.project(StorageProjection::ElementFromStart(bray_symbols::SymbolOrdinal::new(index)));
        }

        // A field access through a borrow observes the referent's field,
        // rather than projecting a field from the borrow value itself.
        if let K::Observation { owner, contents, kind } = self.kind() {
            let selected = contents.as_ref().clone().project(projection);

            return Self::projected_observation(*kind, selected, || owner.as_ref().clone().project(projection));
        }

        if let K::Borrowed(value) = self.kind() {
            return value.as_ref().clone().project(projection).borrowed();
        }

        // A contract can't name the target of an owned indirection, so only the terms of a body do.
        if projection == StorageProjection::OwnedTarget {
            return match self.kind() {
                K::Unknown => self,
                K::Constructed(base, fields) => fields
                    .iter()
                    .find(|(field, _)| *field == projection)
                    .map_or_else(|| base.as_ref().clone().project(projection), |(_, target)| target.clone()),
                _ => ExecutionCondition::new(K::Projection(projection, Arc::new(self))),
            };
        }

        if !projection.names_component() {
            return match self.kind() {
                K::Constructed(_, fields) => fields
                    .iter()
                    .find(|(candidate, _)| *candidate == projection)
                    .map(|(_, value)| value.clone())
                    .unwrap_or_else(ExecutionCondition::unknown),
                _ => ExecutionCondition::unknown(),
            };
        }

        match self.kind() {
            K::Present(value) if projection == StorageProjection::NullableValue => value.as_ref().clone(),
            K::Input(name) => ExecutionCondition::new(K::Input(name.clone().component(projection))),
            K::Tagged(_, value) => value.as_ref().clone().project(projection),
            // Retain the nullable owner's identity when extracting its payload. Rewrapping
            // that payload can then name the acquisition witness without asserting presence.
            K::Constructed(_, _) if projection == StorageProjection::NullableValue => {
                ExecutionCondition::new(K::Projection(projection, Arc::new(self)))
            }
            K::Projection(StorageProjection::NullableValue, owner)
                if let K::Constructed(base, fields) = owner.kind() =>
            {
                fields
                    .iter()
                    .find(|(field, _)| *field == StorageProjection::NullableValue)
                    .map(|(_, value)| value.clone().project(projection))
                    .unwrap_or_else(|| {
                        base.as_ref()
                            .clone()
                            .project(StorageProjection::NullableValue)
                            .project(projection)
                    })
            }
            K::Constructed(base, fields) => fields
                .iter()
                .find(|(candidate, _)| *candidate == projection)
                .map(|(_, value)| value.clone())
                .unwrap_or_else(|| {
                    // A slice with other elements than before names them by another slice that holds them.
                    let elements = fields.iter().find(|(candidate, _)| {
                        *candidate == StorageProjection::AnyElement
                            && matches!(projection, StorageProjection::ElementFromStart(_))
                    });

                    elements
                        .map_or(base.as_ref(), |(_, elements)| elements)
                        .clone()
                        .project(projection)
                }),
            K::Unknown | K::Discriminant(_) | K::Descriptor(..) => ExecutionCondition::unknown(),
            _ => ExecutionCondition::new(K::Projection(projection, Arc::new(self))),
        }
    }

    /// Returns the element of a sequence at an index.
    pub(crate) fn element(self, index: Self) -> Self {
        use bray_bound_tree::StorageProjection;

        if let K::Repeated(element) = self.kind() {
            return element.as_ref().clone();
        }

        if self.is_unknown() || index.is_unknown() {
            return Self::unknown();
        }

        // An element of a slice is an element of the whole sequence.
        if let K::Slice { sequence, start, .. } = self.kind() {
            let index = match start {
                Some(start) => start.as_ref().clone().plus(index),
                None => index,
            };

            return sequence.as_ref().clone().element(index);
        }

        match self.kind() {
            K::Updated { index: updated, element, .. } if **updated == index => return element.as_ref().clone(),
            K::Constructed(_, fields) => {
                let elements = fields.iter().find(|(field, _)| *field == StorageProjection::AnyElement);

                if let Some((_, elements)) = elements {
                    return elements.clone().element(index);
                }
            }
            _ => {}
        }

        match index.constant_position() {
            Some(position) => self.project(position),
            None => Self::new(K::Element(Arc::new(self), Arc::new(index))),
        }
    }

    /// Returns the element that an index selects, when the index is a constant.
    pub(crate) fn constant_position(&self) -> Option<bray_bound_tree::StorageProjection> {
        let K::Literal(value) = self.computed_value().kind() else {
            return None;
        };

        let position = crate::execution_guarantees::solver::literal_integer(value)?;

        Some(bray_bound_tree::StorageProjection::ElementFromStart(
            bray_symbols::SymbolOrdinal::new(u32::try_from(position).ok()?),
        ))
    }

    /// Returns the elements of a sequence from `start` up to `end`, or to its first and last element.
    pub(crate) fn slice(self, start: Option<Self>, end: Option<Self>) -> Self {
        if [Some(&self), start.as_ref(), end.as_ref()]
            .into_iter()
            .flatten()
            .any(Self::contains_unknown)
        {
            return Self::unknown();
        }

        let start = start.filter(|start| start.integer().is_none_or(|(_, start)| start != 0.into()));

        if start.is_none() && end.is_none() {
            return self;
        }

        if let K::Borrowed(value) = self.kind() {
            return value.as_ref().clone().slice(start, end).borrowed();
        }

        let (sequence, start, end) = match self.kind() {
            // The bounds of a slice of a slice count from the start of the first one.
            K::Slice { sequence, start: Some(outer), end: outer_end } => {
                let after = |bound: Self| outer.as_ref().clone().plus(bound);

                (
                    Arc::clone(sequence),
                    Some(start.map_or_else(|| outer.as_ref().clone(), after)),
                    end.map(after).or_else(|| outer_end.as_deref().cloned()),
                )
            }
            K::Slice { sequence, start: None, end: outer_end } => {
                (Arc::clone(sequence), start, end.or_else(|| outer_end.as_deref().cloned()))
            }
            _ => (Arc::new(self), start, end),
        };

        Self::new(K::Slice {
            sequence,
            start: start.map(Arc::new),
            end: end.map(Arc::new),
        })
    }

    /// Returns the sum of two integers.
    fn plus(self, other: Self) -> Self {
        match (self.integer(), other.integer()) {
            (Some((_, zero)), _) if zero == 0.into() => other,
            (_, Some((_, zero))) if zero == 0.into() => self,
            (Some((ty, left)), Some((_, right))) => Self::integer_literal(ty, left + right),
            _ => Self::operation(bray_bound_tree::BoundOperator::Add, vec![self, other]),
        }
    }

    fn integer_literal(ty: bray_symbols::TypeId, value: num_bigint::BigInt) -> Self {
        let value = bray_symbols::ConstantValueKind::Integer(crate::constant::from_big_integer(value));

        Self::new(K::Literal(bray_symbols::ConstantValueData::new(ty, value).into()))
    }

    /// Returns an integer literal and its type.
    fn integer(&self) -> Option<(bray_symbols::TypeId, num_bigint::BigInt)> {
        let K::Literal(value) = self.computed_value().kind() else {
            return None;
        };

        Some((value.ty(), crate::execution_guarantees::solver::literal_integer(value)?))
    }

    /// Returns the index that lies `position` after this one, when this one is a literal.
    fn position_after(&self, position: bray_symbols::SymbolOrdinal) -> Option<Self> {
        let (ty, start) = self.integer()?;

        Some(Self::integer_literal(ty, start + position.raw()))
    }

    /// Returns the elements of a sequence once the one at an index is another value.
    pub(crate) fn updated(self, index: Self, element: Self) -> Self {
        if self.is_unknown() || index.is_unknown() {
            return Self::unknown();
        }

        let sequence = match self.kind() {
            K::Updated { sequence, index: updated, .. } if **updated == index => Arc::clone(sequence),
            _ => Arc::new(self),
        };

        Self::new(K::Updated {
            sequence,
            index: Arc::new(index),
            element: Arc::new(element),
        })
    }

    /// Returns the raw pointer `count` elements after this one.
    pub(crate) fn offset(self, count: Self) -> Self {
        if self.is_unknown() || count.is_unknown() {
            return Self::unknown();
        }

        if let K::Literal(value) = count.computed_value().kind()
            && crate::execution_guarantees::solver::literal_integer(value).is_some_and(|value| value == 0.into())
        {
            return self;
        }

        Self::new(K::Offset(Arc::new(self), Arc::new(count)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{ExecutionCondition, ExecutionConditionKind as K};
    use crate::ValueName;
    use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
    use bray_bound_tree::StorageProjection;
    use bray_symbols::SymbolOrdinal;

    #[test]
    fn scalar_and_reference_projections_keep_their_roles() {
        let owner = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(0))));
        let child = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(1))));
        let field = StorageProjection::TupleElement(SymbolOrdinal::new(0));
        let data = ExecutionCondition::constructed(owner.clone(), [(field, child.clone())].into());
        let copied = ExecutionCondition::scalar_observation(owner.clone(), data.clone()).project(field);

        assert_eq!(copied.observation_kind(), Some(ObservationKind::Scalar));
        assert_eq!(copied.storage_contents().map(|(_, contents)| contents), Some(&child));
        assert_eq!(copied.ownership_identity(), None);
        assert!(!child.is_owned_projection_of(&copied));

        let loan = data.borrowed().project(StorageProjection::TupleElement(SymbolOrdinal::new(0)));

        assert_eq!(loan.ownership_identity().map(|(is_borrowed, _)| is_borrowed), Some(true));

        assert!(!child.is_owned_projection_of(&loan));
        assert_eq!(loan.into_referent(), child);

        let descriptor = owner.clone().borrowed();

        let copied_views = ExecutionCondition::scalar_observation(
            owner,
            ExecutionCondition::constructed(ExecutionCondition::unknown(), [(field, descriptor.clone())].into()),
        );

        assert_eq!(copied_views.project(field), descriptor);
    }
}
