//! Finds the callable values in a value whose declared type hides borrows, and decides what they can store there.

use std::collections::BTreeSet;

use bray_checker::flow::InputPart;
use bray_ir::{
    MirAnonymousCallableReference, MirCallTarget, MirCallableSelection, MirOperand, MirOperationKind, MirUnit,
};
use bray_symbols::{CallableTypeData, ExecutionProperty, TypeData, TypeId};

use super::super::borrows::TypeContents;
use super::super::callees::called;
use super::super::declared_inputs::{input_position, paired_parts, produced_by};
use crate::compilation::Compilation;
use crate::compilation::binder::ClauseInputs;
use crate::fact::{CancellationToken, FactQueryError};

/// Which way a value goes between generic code and code that knows the types.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Flow {
    /// Generic code gets the value.
    ToGeneric,
    /// The value comes from generic code.
    FromGeneric,
    /// Either side can replace the value that the other one uses.
    Both,
}

impl Flow {
    /// Returns which way the arguments of a callable go that itself goes this way.
    const fn reversed(self) -> Self {
        match self {
            Self::ToGeneric => Self::FromGeneric,
            Self::FromGeneric => Self::ToGeneric,
            Self::Both => Self::Both,
        }
    }
}

/// Where a value comes from, as far as it says more than the type of the value.
enum ValueSource<'mir> {
    /// A callable value, with the type that its declaration states or that it had before conversions.
    Callable(TypeId),
    /// The elements of a tuple or an array, or the value in a nullable value.
    Parts(&'mir [MirOperand]),
    /// A default value, which the generic declaration itself supplies.
    Default,
    Unknown,
}

/// A search for callable values that can store a borrow behind one that generic code doesn't see.
pub(super) struct StoreSearch<'body> {
    pub(super) compilation: &'body Compilation,
    pub(super) mir: &'body MirUnit,
    pub(super) cancellation: &'body CancellationToken,
    /// Which types show a borrow that code can store another borrow behind.
    pub(super) stores: TypeContents,
    /// Which types lead to such a borrow through another one.
    pub(super) deeper: TypeContents,
    pub(super) borrows: TypeContents,
}

impl StoreSearch<'_> {
    /// Returns whether a value of the type `own`, for which a declaration writes the type `stated`, brings generic code a
    /// callable that can store a borrow where the code can't see it. `value` is the value itself, when there is one.
    pub(super) fn finds_store(
        &mut self,
        stated: TypeId,
        own: TypeId,
        flow: Flow,
        value: Option<&MirOperand>,
    ) -> Result<bool, FactQueryError> {
        let values = self.compilation.semantic_value_store()?;
        let stated = self.compilation.self_subject(stated, self.cancellation)?;

        if stated == own || values.type_is_concrete(stated) {
            return Ok(false);
        }

        let source = match value {
            Some(value) => self.source_of(value)?,
            None => ValueSource::Unknown,
        };

        let parts = match source {
            ValueSource::Default => return Ok(false),
            ValueSource::Parts(parts) => parts,
            ValueSource::Callable(_) | ValueSource::Unknown => &[],
        };

        if let (TypeData::Callable(stated), TypeData::Callable(callable)) =
            (values.type_data(stated), values.type_data(own))
        {
            let declared = match source {
                ValueSource::Callable(declared) => self.compilation.value_type(declared)?,
                _ => callable,
            };

            if flow != Flow::FromGeneric && self.stores_unseen(stated, declared)? {
                return Ok(true);
            }

            for (stated, own) in stated.parameters().iter().zip(callable.parameters()) {
                if self.finds_store(stated.ty(), own.ty(), flow.reversed(), None)? {
                    return Ok(true);
                }
            }

            return self.finds_store(stated.result(), callable.result(), flow, None);
        }

        for (index, part) in paired_parts(values, stated, own).into_iter().flatten().enumerate() {
            let flow = if part.is_replaceable {
                Flow::Both
            } else {
                flow
            };

            // All elements of an array have one type.
            let holders = match parts {
                [] if matches!(source, ValueSource::Callable(_)) => vec![value],
                [] => vec![None],
                parts if matches!(values.type_data(own), TypeData::Tuple(_)) => vec![parts.get(index)],
                parts => parts.iter().map(Some).collect(),
            };

            for value in holders {
                if self.finds_store(part.stated, part.own, flow, value)? {
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }

    /// Returns whether a call of a callable with the declaration `own` can store a borrow behind one that the callable
    /// type `stated` hides.
    fn stores_unseen(&mut self, stated: &CallableTypeData, own: &CallableTypeData) -> Result<bool, FactQueryError> {
        let body = own.phase_behaviors().body();

        // A pure call changes nothing.
        if body.promises(ExecutionProperty::Pure) {
            return Ok(false);
        }

        let stated = ClauseInputs::of_type(stated);
        let inputs = ClauseInputs::of_type(own);

        let stated_reach = self.compilation.input_reach(&stated, self.cancellation)?;
        let reach = self.compilation.own_reach(&inputs, &stated, self.cancellation)?;

        let types = own.parameters().iter().map(|parameter| parameter.ty()).collect::<Vec<_>>();
        let changed = self.changed_inputs(own, &types)?;
        let mut hidden = Vec::new();

        for (position, own) in (0..).zip(&types) {
            // Behind a shared borrow, most values stay as they are.
            if changed.as_ref().is_none_or(|changed| changed.contains(&position))
                && self.compilation.may_contain(*own, &mut self.stores)?
            {
                hidden.push(position);
            }
        }

        let hides = self.compilation.hidden_positions(&reach, &stated_reach, &mut self.stores)?;

        hidden.retain(|position| hides.contains(position));

        let [only] = *hidden else {
            return Ok(!hidden.is_empty());
        };

        // Within the storage behind one borrow, what is stored there can move and be copied.
        let brought = reach[usize::try_from(only).expect("a position fits")]
            .brought_type()
            .expect("an input with hidden borrows has a type");

        if self
            .compilation
            .holds_several_borrows(brought, &mut BTreeSet::new(), &mut self.borrows)?
            || self.compilation.may_contain(brought, &mut self.deeper)?
        {
            return Ok(true);
        }

        for (position, own) in (0..).zip(&types) {
            if position != only && self.compilation.may_contain(*own, &mut self.borrows)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Returns the positions of the inputs that a call can store a borrow in, when a clause of the callable says what a
    /// call changes.
    fn changed_inputs(
        &mut self,
        callable: &CallableTypeData,
        types: &[TypeId],
    ) -> Result<Option<BTreeSet<u32>>, FactQueryError> {
        let Some(writes) = callable.phase_behaviors().body().clauses().writes() else {
            return Ok(None);
        };

        let written = writes
            .iter()
            .filter_map(|path| {
                Some(InputPart {
                    position: input_position(*path.root(), 0)?,
                    path: path.steps().into(),
                    kept: false,
                    shared: false,
                    written: true,
                })
            })
            .collect::<Vec<_>>();

        let input = |position: u32| types.get(usize::try_from(position).expect("a position fits")).copied();
        let mut changed = BTreeSet::new();

        for part in self.compilation.part_projections(&written, input, self.cancellation)? {
            let ty = part
                .path
                .last()
                .map(|step| step.result_type())
                .or_else(|| input(part.position))
                .expect("a written part belongs to an input");

            if self.compilation.may_contain(ty, &mut self.borrows)? {
                changed.insert(part.position);
            }
        }

        Ok(Some(changed))
    }

    fn source_of<'mir>(&self, value: &'mir MirOperand) -> Result<ValueSource<'mir>, FactQueryError>
    where
        Self: 'mir,
    {
        let mut value = value;

        loop {
            return Ok(match produced_by(self.mir, value) {
                Some(MirOperationKind::DeclaredCallable(selection)) => self.function_source(selection)?,
                Some(MirOperationKind::AnonymousCallable(MirAnonymousCallableReference::Bound(key))) => {
                    ValueSource::Callable(self.compilation.anonymous_callable_type(key, self.cancellation)?)
                }
                Some(MirOperationKind::Convert { operand, .. }) => {
                    value = operand;

                    continue;
                }
                Some(MirOperationKind::Aggregate(aggregate)) => ValueSource::Parts(aggregate.operands()),
                Some(operation)
                    if called(operation)
                        .is_some_and(|call| matches!(call.target(), MirCallTarget::DefaultValue { .. })) =>
                {
                    ValueSource::Default
                }
                _ => {
                    let ty = self.mir.operand_type(value).expect("an operand belongs to its body");

                    match self.compilation.semantic_value_store()?.type_data(ty) {
                        TypeData::Callable(_) => ValueSource::Callable(ty),
                        _ => ValueSource::Unknown,
                    }
                }
            });
        }
    }

    fn function_source(&self, selection: &MirCallableSelection) -> Result<ValueSource<'static>, FactQueryError> {
        Ok(self
            .compilation
            .function_type(selection.reference().instance(), selection.trait_dispatch(), self.cancellation)?
            .map_or(ValueSource::Unknown, ValueSource::Callable))
    }
}
