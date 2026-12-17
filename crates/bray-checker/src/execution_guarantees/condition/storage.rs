use crate::execution_guarantees::ExecutionDeferredValue;
use bray_bound_tree::{StorageCapturedValue, StorageProjection};
use bray_symbols::CapturedValueOperation as Operation;
use std::sync::Arc;

use super::{ExecutionCondition, ExecutionConditionKind as K, ExecutionOperands};

impl ExecutionCondition {
    /// Retains the captured environment on the actual value rather than in an owner lookup table.
    pub(crate) fn with_deferred_value(
        self,
        frame: std::sync::Arc<crate::execution_guarantees::ExecutionDeferredValue>,
    ) -> Self {
        if let K::CapturedValue { value, storage } = self.kind() {
            return value
                .as_ref()
                .clone()
                .with_deferred_value(frame)
                .captured_value(storage.clone());
        }

        let value = match self.kind() {
            K::DeferredValue { value, .. } => std::sync::Arc::clone(value),
            _ => std::sync::Arc::new(self),
        };

        Self::new(K::DeferredValue { value, frame })
    }

    /// Captures physical information with this evaluated value, sharing its data and carried graph.
    pub(crate) fn captured_value(
        self,
        storage: impl std::borrow::Borrow<StorageCapturedValue> + Into<Arc<StorageCapturedValue>>,
    ) -> Self {
        if self.captured_storage() == Some(storage.borrow()) {
            return self;
        }

        let value = match self.kind() {
            K::CapturedValue { value, .. } => Arc::clone(value),
            _ => Arc::new(self),
        };

        Self::new(K::CapturedValue { value, storage: storage.into() })
    }

    pub(crate) fn captured_storage(&self) -> Option<&bray_bound_tree::StorageCapturedValue> {
        match self.kind() {
            K::CapturedValue { storage, .. } => Some(storage),
            _ => None,
        }
    }

    /// The inline snapshot under a data observation, stopping at reference descriptors.
    pub(crate) fn inline_captured_storage(&self) -> Option<&bray_bound_tree::StorageCapturedValue> {
        let mut value = self;

        loop {
            match value.inline_contents().kind() {
                K::CapturedValue { storage, .. } => return Some(storage),
                K::Tagged(_, contents) => value = contents,
                _ => return None,
            }
        }
    }

    /// Proof data observes the value, independently of physical transport metadata.
    /// CurrentValues retains the paired snapshot for storage propagation and fixed-point equality.
    pub(crate) fn without_captured_storage(&self) -> Self {
        if !self.contains_storage() {
            return self.clone();
        }

        self.without_storage_memo(|value| {
            Self::map_value_metadata(
                Self::contains_storage,
                |_| None,
                |_| false,
                |_, frame| Some(Arc::clone(frame)),
                false,
            )(value)
        })
    }

    /// Reads the predicate's data observation without altering the current carrier tree.
    pub(super) fn predicate_value(&self) -> Self {
        Self::map_value_metadata(
            |value| value.contains_storage() || value.contains_redundant_reference_context(),
            |_| None,
            |_| false,
            |_, frame| Some(Arc::clone(frame)),
            true,
        )(self)
    }

    fn map_value_metadata(
        visit: impl Fn(&Self) -> bool,
        mut storage: impl FnMut(&Arc<StorageCapturedValue>) -> Option<Arc<StorageCapturedValue>>,
        keep: impl Fn(&Self) -> bool,
        mut deferred: impl FnMut(
            &Arc<ExecutionDeferredValue>,
            &Arc<ExecutionDeferredValue>,
        ) -> Option<Arc<ExecutionDeferredValue>>,
        canonical_references: bool,
    ) -> impl FnMut(&Self) -> Self {
        use std::collections::HashMap;

        // Retain each original while its address indexes this traversal.
        let mut mapped = HashMap::<*const K, (Self, Self)>::new();
        let mut frames = HashMap::new();

        move |root| {
            if !visit(root) {
                return root.clone();
            }

            let key = std::ptr::from_ref(root.kind());

            if let Some((_, updated)) = mapped.get(&key) {
                return updated.clone();
            }

            let mut pending = vec![(root, false)];

            while let Some((value, expanded)) = pending.pop() {
                let key = std::ptr::from_ref(value.kind());

                if mapped.contains_key(&key) {
                    continue;
                }

                if !expanded {
                    pending.push((value, true));

                    if let K::DeferredValue { value: data, .. } = value.kind()
                        && !keep(value)
                    {
                        if visit(data) {
                            pending.push((data.as_ref(), false));
                        }
                    } else {
                        let _ = value.kind().try_for_each_structural_child(&mut |child| {
                            if visit(child) {
                                pending.push((child, false));
                            }

                            std::ops::ControlFlow::Continue(())
                        });
                    }

                    continue;
                }

                let mapped_child = |child: &Self| mapped.get(&std::ptr::from_ref(child.kind())).map(|(_, value)| value);
                let child = |child: &Self| mapped_child(child).map_or_else(|| child.clone(), Clone::clone);

                let changed = |original: &Self| {
                    mapped_child(original).is_some_and(|mapped| !std::ptr::eq(mapped.kind(), original.kind()))
                };

                let rewritten = match value.kind() {
                    K::CapturedValue { value: data, storage: original } => match storage(original) {
                        None => child(data),
                        Some(snapshot) if !changed(data) && Arc::ptr_eq(&snapshot, original) => value.clone(),
                        Some(snapshot) => {
                            Self::new(K::CapturedValue { value: Arc::new(child(data)), storage: snapshot })
                        }
                    },
                    K::DeferredValue { value: data, .. } if !keep(value) => child(data),
                    K::DeferredValue { value: data, frame } => {
                        let updated = frames.entry(Arc::as_ptr(frame)).or_insert_with(|| {
                            let mapped_frame = if frame.conditions().any(changed) {
                                Arc::new(
                                    frame
                                        .try_map_conditions(|condition| {
                                            Ok::<_, std::convert::Infallible>(child(condition))
                                        })
                                        .expect("mapping existing conditions is infallible"),
                                )
                            } else {
                                Arc::clone(frame)
                            };

                            deferred(frame, &mapped_frame)
                        });

                        match updated {
                            None => child(data),
                            Some(updated) if !changed(data) && Arc::ptr_eq(updated, frame) => value.clone(),
                            Some(updated) => child(data).with_deferred_value(Arc::clone(updated)),
                        }
                    }
                    K::Observation {
                        owner,
                        contents,
                        kind: super::ExecutionObservationKind::Reference,
                    } if canonical_references => {
                        let context = mapped_child(owner).unwrap_or(owner);
                        let mut reached = mapped_child(contents).unwrap_or(contents);

                        while let Some(data) = Self::redundant_reference_contents(context, reached) {
                            reached = data;
                        }

                        if std::ptr::eq(context.kind(), owner.kind()) && std::ptr::eq(reached.kind(), contents.kind()) {
                            value.clone()
                        } else {
                            Self::reference_value(context.clone(), reached.clone())
                        }
                    }
                    _ if value
                        .kind()
                        .try_for_each_structural_child(&mut |original| {
                            if changed(original) {
                                std::ops::ControlFlow::Break(())
                            } else {
                                std::ops::ControlFlow::Continue(())
                            }
                        })
                        .is_break() =>
                    {
                        value.map_children(child)
                    }
                    _ => value.clone(),
                };

                mapped.insert(key, (value.clone(), rewritten));
            }

            mapped[&std::ptr::from_ref(root.kind())].1.clone()
        }
    }

    /// Applies a checked value operation. Bounds never enter this constructor.
    pub(crate) fn storage_value(operation: Operation<StorageProjection>, operands: ExecutionOperands) -> Self {
        assert_eq!(
            operation.operand_count(),
            operands.len(),
            "checked captured-value operation retains its operands"
        );

        match (operation, operands.as_ref()) {
            (Operation::Present, [value]) => return Self::new(K::Present(std::sync::Arc::new(value.clone()))),
            (Operation::Inline, [value])
                if value.is_unknown()
                    || matches!(value.computed_value().kind(), K::StorageValue(Operation::Inline, _)) =>
            {
                return value.clone();
            }
            (Operation::Append, [prefix, value]) => {
                if let K::StorageValue(Operation::OwningStorage(pointer), values) = prefix.computed_value().kind() {
                    return Self::storage_value(
                        Operation::OwningStorage(*pointer),
                        vec![Self::storage_value(
                            Operation::Append,
                            vec![values[0].clone(), value.clone()].into(),
                        )]
                        .into(),
                    );
                }
            }
            (Operation::Read, [value]) => {
                let contents = value.loan_contents().cloned().unwrap_or_else(|| {
                    assert!(
                        value.computed_value().is_unknown(),
                        "a checked captured read receives one reference layer: {value:?}"
                    );

                    Self::unknown()
                });

                let context = match contents.observation_kind() {
                    // A checked view can already name the actual storage of its
                    // referent. The descriptor's handle would supply a second
                    // context for the same reached object.
                    Some(super::ExecutionObservationKind::Owned | super::ExecutionObservationKind::Scalar) => {
                        contents.owner_identity()
                    }
                    _ => value.owner_identity(),
                };

                return Self::scalar_observation(context.clone(), contents);
            }
            (Operation::Add | Operation::Subtract, [left, right]) => {
                return Self::operation(
                    if operation == Operation::Add {
                        bray_bound_tree::BoundOperator::Add
                    } else {
                        bray_bound_tree::BoundOperator::Subtract
                    },
                    vec![
                        left.computed_value().clone(),
                        right.computed_value().clone(),
                    ],
                );
            }
            (Operation::Reference, [owner, contents]) => {
                let value = Self::reference_value(owner.owner_identity().clone(), contents.clone());

                return match owner.inline_captured_storage() {
                    Some(storage) => value.captured_value(storage.clone()),
                    None => value,
                };
            }
            (Operation::Owned, [owner, contents]) => {
                return Self::owned_value(owner.copied_value().clone(), contents.copied_value().clone());
            }
            (Operation::Scalar, [owner, contents]) => return Self::scalar_observation(owner.clone(), contents.clone()),
            (Operation::Select(projection), [value]) => {
                if let K::Constructed(_, fields) = value.computed_value().kind()
                    && let Some((_, value)) = fields.iter().find(|(field, _)| *field == projection)
                {
                    return value.clone();
                }

                if projection != StorageProjection::OwnedTarget {
                    return value.clone().project(projection);
                }
            }
            (Operation::Last | Operation::Remainder, [prefix]) => {
                if let K::StorageValue(Operation::OwningStorage(pointer), values) = prefix.computed_value().kind() {
                    let selected = Self::storage_value(operation, vec![values[0].clone()].into());

                    return if operation == Operation::Remainder {
                        Self::storage_value(Operation::OwningStorage(*pointer), vec![selected].into())
                    } else {
                        selected
                    };
                }

                if let K::StorageValue(Operation::Append, values) = prefix.computed_value().kind() {
                    return values[usize::from(operation == Operation::Last)].clone();
                }

                if let Some(bounds) = prefix.inline_captured_storage() {
                    return Self::new(K::StorageValue(operation, operands.clone())).captured_value(bounds.bounded());
                }
            }
            _ => {}
        }

        Self::new(K::StorageValue(operation, operands))
    }
}
