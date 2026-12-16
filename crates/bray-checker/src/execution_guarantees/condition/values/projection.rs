use super::super::{ExecutionCondition, ExecutionConditionKind as K};
use crate::execution_guarantees::ExecutionObservationKind as ObservationKind;
use std::sync::Arc;

impl ExecutionCondition {
    pub(crate) fn requiring_trusted_predicates(self) -> Self {
        match self.kind() {
            K::Predicate(_, _, _) => ExecutionCondition::new(K::Trusted(Arc::new(self))),
            K::Operation(operator, operands) => Self::operation(
                *operator,
                operands
                    .iter()
                    .map(|operand| operand.clone().requiring_trusted_predicates())
                    .collect(),
            ),
            _ => self,
        }
    }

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
        let value = self.predicate_value();

        // A by-value predicate observes copied data. A borrowed argument
        // retains its storage context even when the contents are equal.
        let mut argument = value.copied_value().clone();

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
            && (contents
                .ownership_identity()
                .is_some_and(|(role, _)| role == ObservationKind::Owned)
                || contents.is_reference_computation())
        {
            // Retain the actual referent or checked reference computation.
            argument = contents.as_ref().clone().borrowed();
        }

        argument
    }

    /// A reference already identifies the same storage context used by its reached data.
    pub(in crate::execution_guarantees::condition) fn redundant_reference_contents<'a>(
        owner: &Self,
        contents: &'a Self,
    ) -> Option<&'a Self> {
        match contents.value_inside_capture().kind() {
            K::Observation {
                owner: context,
                contents,
                kind: ObservationKind::Owned,
            } if context.as_ref() == owner => Some(contents),
            _ => None,
        }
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

        if let K::CapturedValue { value, storage } = self.kind() {
            let selected = value.as_ref().clone().project(projection);

            return if selected.captured_storage().is_some() {
                selected
            } else {
                selected.captured_value(storage.project(projection))
            };
        }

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

        if let (
            K::StorageValue(bray_symbols::CapturedValueOperation::OwningStorage(_), _),
            StorageProjection::ElementFromEnd(index),
        ) = (self.computed_value().kind(), projection)
        {
            let mut prefix = self;

            for _ in 0..index.raw() {
                prefix = Self::storage_value(bray_symbols::CapturedValueOperation::Remainder, vec![prefix].into());
            }

            return Self::storage_value(bray_symbols::CapturedValueOperation::Last, vec![prefix].into());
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
            K::StorageValue(bray_symbols::CapturedValueOperation::Inline, values) => Self::storage_value(
                bray_symbols::CapturedValueOperation::Inline,
                vec![values[0].clone().project(projection)].into(),
            ),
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

        if let K::Literal(value) = index.computed_value().kind()
            && let Some(position) =
                crate::execution_guarantees::solver::literal_integer(value).and_then(|value| u32::try_from(value).ok())
        {
            return self.project(StorageProjection::ElementFromStart(bray_symbols::SymbolOrdinal::new(position)));
        }

        Self::new(K::Element(Arc::new(self), Arc::new(index)))
    }

    /// Update retained data along a checked storage path without losing its selectors.
    pub(crate) fn with_component(&self, path: &[bray_bound_tree::StorageProjection], value: Self) -> Self {
        if path.is_empty() {
            return value;
        }

        self.replace_component_data(path, value.into_component_data())
    }

    fn replace_component_data(&self, path: &[bray_bound_tree::StorageProjection], value: Self) -> Self {
        use bray_bound_tree::StorageProjection;

        let Some((projection, rest)) = path.split_first() else {
            return value;
        };

        if let K::CapturedValue { value: current, storage } = self.kind() {
            let updated = storage.with_component(path, value.inline_captured_storage());

            return current.replace_component_data(path, value).captured_value(updated);
        }

        if let Some(data) = self.current_referent() {
            return self.with_referent(data.replace_component_data(path, value));
        }

        if let K::Observation { owner, contents, kind } = self.kind() {
            return Self::observation(owner.as_ref().clone(), contents.replace_component_data(path, value), *kind);
        }

        if let Some(snapshot) = self.nullable_payload_snapshot() {
            let updated = snapshot.replace_component_data(path, value);

            if updated == *snapshot {
                return self.clone();
            }

            let K::Projection(_, owner) = self.kind() else {
                unreachable!("a nullable payload snapshot retains its owner projection");
            };

            return owner
                .replace_component_data(&[StorageProjection::NullableValue], updated)
                .project(StorageProjection::NullableValue);
        }

        // Stored components contain payload data. The extraction view retains
        // its owner separately and must not become its own payload's backing.
        let previous = self.clone().project(*projection).into_component_data();
        let child = previous.replace_component_data(rest, value);

        if child == previous {
            return self.clone();
        }

        Self::constructed(self.clone(), Arc::from([(*projection, child)]))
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

        assert_eq!(
            loan.ownership_identity().map(|(role, _)| role),
            Some(ObservationKind::Reference)
        );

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
