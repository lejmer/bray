//! Checks of the asserted requirements and postconditions of a callable in its body.

use bray_bound_tree::{AnyBoundNodeId, BoundNodeOrigin, StorageIdentity};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirEdge, MirOperand, MirOperationKind, MirPlace, MirProjectionKind, MirSourceAnchor, MirTerminatorKind,
};
use bray_symbols::{BorrowKind, ReceiverMode, TypeId};

use super::super::LoweringError;
use super::super::lowerer::Lowerer;
use super::checks::CalledImplementation;
use crate::input::EntryCheck;

impl Lowerer<'_> {
    /// Checks what the declaration asserts beyond the trait member that it fulfills, before user code runs. Only calls
    /// through the trait run these checks.
    pub(in crate::lowering) fn lower_entry_checks(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
        body: AnyBoundNodeId,
    ) -> Result<MirBlockId, LoweringError> {
        let Some(checks) = self.input.body_checks() else {
            return Ok(block);
        };

        for check in checks.requirements.iter() {
            let condition = self.contract_entry_value(block, source, check, None)?;

            let (success, failure) = self.branch_on_boolean(block, source, condition)?;

            self.builder.mark_entry_check(block);

            let message = self.assertion_message(check.message)?;

            self.finish_assertion_report(body, failure, source, message)?;

            block = success;
        }

        Ok(block)
    }

    /// Evaluates the guards that the asserted postconditions read, once, before user
    /// code runs. Each check then reads whether its guards held at entry. An inner guard may be
    /// defined only where its enclosing guards hold, so it is evaluated only there.
    pub(in crate::lowering) fn lower_postcondition_guards(
        &mut self,
        mut block: MirBlockId,
        source: &MirSourceAnchor,
    ) -> Result<MirBlockId, LoweringError> {
        let postconditions = self.input.asserted_postconditions();

        // Whether each evaluated chain of enclosing guards held. Sibling groups can have equal
        // guard predicates over different inputs, so a guard is identified with its inputs.
        let mut evaluated = Vec::<(&[EntryCheck], MirPlace)>::new();
        let mut held = Vec::with_capacity(postconditions.len());

        for entry in postconditions {
            let mut enclosing = None::<MirPlace>;

            for depth in 1..=entry.guards.len() {
                let chain = &entry.guards[..depth];

                let place = match evaluated.iter().find(|(guards, _)| *guards == chain) {
                    Some((_, place)) => Self::retained_place(place),
                    None => {
                        let (continued, place) =
                            self.lower_postcondition_guard(block, source, &chain[depth - 1], enclosing.as_ref())?;

                        evaluated.push((chain, Self::retained_place(&place)));
                        block = continued;

                        place
                    }
                };

                enclosing = Some(place);
            }

            held.push(enclosing);
        }

        self.postcondition_guards = held;

        Ok(block)
    }

    /// Evaluates one guard where its enclosing guards held, and stores whether they all held.
    fn lower_postcondition_guard(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        guard: &EntryCheck,
        enclosing: Option<&MirPlace>,
    ) -> Result<(MirBlockId, MirPlace), LoweringError> {
        let boolean = self.representation_type(RepresentationRole::ScalarBool)?;

        let Some(enclosing) = enclosing else {
            let value = self.contract_entry_value(block, source, guard, None)?;

            let place = self.materialize_synthetic_place(block, Self::retained_source(source), value, boolean)?;

            return Ok((block, place));
        };

        let joined = self
            .builder
            .push_block(Self::retained_source(source), self.builder.block_kind(block))?;

        let value = self
            .builder
            .push_block_parameter(joined, Self::retained_source(source), boolean)?;

        let held = MirOperand::Copy(Self::retained_place(enclosing));

        let (evaluated, skipped) = self.branch_on_boolean(block, source, Self::retained_operand(&held))?;

        let guard = self.contract_entry_value(evaluated, source, guard, None)?;

        // Where an enclosing guard didn't hold, the chain didn't either.
        for (block, value) in [(evaluated, guard), (skipped, held)] {
            self.builder.set_terminator(
                block,
                Self::retained_source(source),
                MirTerminatorKind::Goto(MirEdge::new(joined, [value])),
            );
        }

        let place =
            self.materialize_synthetic_place(joined, Self::retained_source(source), MirOperand::Value(value), boolean)?;

        Ok((joined, place))
    }

    /// Checks each asserted postcondition at a normal completion, after every local is
    /// cleaned up and before the parameters are. A failed check panics out of the callable, past
    /// any catch in its body.
    pub(in crate::lowering) fn lower_postcondition_checks(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        exit: AnyBoundNodeId,
        value: Option<(MirOperand, TypeId)>,
    ) -> Result<(MirBlockId, Option<(MirOperand, TypeId)>), LoweringError> {
        let postconditions = self.input.asserted_postconditions();

        if postconditions.is_empty() {
            return Ok((block, value));
        }

        // Entries of the trait member read its `T?`, and those of the declaration read the `T` in it.
        let presents_result = self.presents_result()
            && postconditions
                .iter()
                .any(|entry| entry.is_inherited && entry.entry.reads_result);

        let retained = self.input_temporaries.len();
        let catches = std::mem::take(&mut self.catch_targets);

        let reads_result = postconditions.iter().any(|entry| entry.entry.reads_result);

        let checked = (|| {
            // The checks branch, so the result moves into a slot that owns it until the return.
            // The predicate helpers borrow it from there.
            let (value, result) = match value {
                Some((value, ty)) if presents_result => {
                    let (value, result) = self.materialize_present_result(block, source, value, ty)?;

                    (Some((value, ty)), Some(result))
                }
                Some((value, ty)) => {
                    let value = self.materialize_owned_input(block, source, value, ty)?;

                    (Some((Self::retained_operand(&value), ty)), Some(value))
                }
                None if reads_result => {
                    let ty = self
                        .input
                        .expression_types()
                        .callable_result_type()
                        .expect("checked callable body retains its result type");

                    let unit = self.unit_operand(ty);

                    let place = self.materialize_synthetic_place(block, Self::retained_source(source), unit, ty)?;

                    (None, Some(MirOperand::Move(place)))
                }
                None => (None, None),
            };

            let mut block = block;

            for (index, entry) in postconditions.iter().enumerate() {
                let result = match &value {
                    Some((value, _)) if !entry.is_inherited => Some(value),
                    _ => result.as_ref(),
                };

                let guards = self.postcondition_guards[index].as_ref().map(Self::retained_place);

                block = self.lower_postcondition_check(
                    block,
                    source,
                    exit,
                    entry,
                    guards,
                    result.filter(|_| entry.entry.reads_result),
                )?;
            }

            Ok((block, value))
        })();

        self.catch_targets = catches;
        self.input_temporaries.truncate(retained);

        checked
    }

    fn lower_postcondition_check(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        exit: AnyBoundNodeId,
        entry: &crate::input::AssertedPostcondition,
        guards: Option<MirPlace>,
        result: Option<&MirOperand>,
    ) -> Result<MirBlockId, LoweringError> {
        let mut checked = block;
        let mut joined = None;

        // The check runs only when every guard of its group held at entry.
        if let Some(guards) = guards {
            let join = self
                .builder
                .push_block(Self::retained_source(source), self.builder.block_kind(block))?;

            let (success, failure) = self.branch_on_boolean(block, source, MirOperand::Copy(guards))?;

            self.goto(failure, source, join)?;
            checked = success;
            joined = Some(join);
        }

        let condition = self.contract_entry_value(checked, source, &entry.entry, result)?;

        let (success, failure) = self.branch_on_assertion(checked, source, condition)?;

        let message = self.assertion_message(entry.entry.message)?;

        self.finish_assertion_report(exit, failure, source, message)?;

        let Some(joined) = joined else {
            return Ok(success);
        };

        self.goto(success, source, joined)?;

        Ok(joined)
    }

    fn goto(&mut self, block: MirBlockId, source: &MirSourceAnchor, target: MirBlockId) -> Result<(), LoweringError> {
        self.builder.set_terminator(
            block,
            Self::retained_source(source),
            MirTerminatorKind::Goto(MirEdge::new(target, [])),
        );

        Ok(())
    }

    /// Evaluates one contract entry of this callable over the current values of the parameters
    /// it reads and, when it reads it, the result.
    fn contract_entry_value(
        &mut self,
        block: MirBlockId,
        source: &MirSourceAnchor,
        clause: &EntryCheck,
        result: Option<&MirOperand>,
    ) -> Result<MirOperand, LoweringError> {
        let receiver = self
            .input
            .body_checks()
            .expect("a checked contract entry belongs to the checks of the body")
            .receiver;

        let origin = BoundNodeOrigin::source(self.input.unit().key().source());

        let mut parameters = self
            .parameter_positions
            .iter()
            .map(|(identity, position)| (*position, *identity))
            .collect::<Vec<_>>();

        parameters.sort_unstable();

        let mut places = Vec::with_capacity(clause.inputs.len() + 1);

        for identity in clause.inputs.iter().map(|position| parameters[*position].1) {
            let ty = self
                .input
                .storage_plan()
                .identity_type(identity)
                .expect("callable parameter retains its planned type");

            let mut place = self.place_for_identity(identity, ty, origin)?;

            // A borrowed receiver is observed through its reference, as at a call.
            if matches!(self.input.storage_plan().identity(identity), Some(StorageIdentity::Receiver(_)))
                && matches!(receiver, Some(ReceiverMode::Shared | ReceiverMode::Mutable))
            {
                let bray_symbols::TypeData::Borrow { target, .. } = self.input.semantic_values().type_data(ty) else {
                    panic!("checked receiver parameter retains its selected borrow");
                };

                place = place.project(MirProjectionKind::Dereference, *target);
            }

            places.push(place);
        }

        if let Some(result) = result {
            let MirOperand::Move(place) = result else {
                panic!("checked postcondition reads its staged result");
            };

            places.push(Self::retained_place(place));
        }

        let mut inputs = Vec::with_capacity(places.len());

        for place in places {
            let ty = self
                .input
                .semantic_values()
                .intern_type(bray_symbols::TypeData::Borrow { kind: BorrowKind::Shared, target: place.ty() })?;

            let borrow = self.builder.push_operation(
                block,
                Self::retained_source(source),
                MirOperationKind::Borrow { kind: BorrowKind::Shared, place },
                Some(ty),
            )?;

            inputs.push(MirOperand::Value(
                borrow.result().expect("borrow operation produces its reference"),
            ));
        }

        self.push_predicate(block, source, &clause.predicate, inputs, CalledImplementation::default())
    }
}
