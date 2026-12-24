use bray_bound_tree::{BoundCallResult, CheckedMemoryOperationKind, ConstructionTarget, StorageProtocolCall};
use bray_compiler_known::{ImplementationHook, RepresentationRole};
use bray_ir::{
    MirAggregate, MirAggregateKind, MirBinaryOperator, MirBlockId, MirBlockKind, MirCall, MirCallReportEdge,
    MirCallTarget, MirCallableReference, MirConstruction, MirEdge, MirMemoryOperation, MirNullableQuery,
    MirNullableQueryKind, MirOperand, MirOperationKind, MirPatternPredicate, MirPlace, MirProjectionKind,
    MirRuntimeReference, MirSourceAnchor, MirStorageKind, MirStoreKind, MirTargetContract, MirTerminatorKind, MirUnit,
    MirUnitBuilder, MirUnitId,
};
use bray_runtime_interface::RuntimeAbiRole;
use bray_symbols::{
    AvailableCompilerKnownSymbols, BorrowKind, CallableAbi, CallableInstanceData, CompilerKnownOrderingRepresentation,
    ConstantValueData, ConstantValueKind, ImplementationRequirementKey, NamedTypeSymbolId, SemanticValueStore,
    StructSymbolId, TypeData, TypeId, UnionVariantSymbolId,
};

use crate::SyntheticLoweringError;

/// The trait function of a type form's part that a built-in comparison of the form calls, and the constraint of the
/// implementation that supplies the part's implementation.
#[derive(Clone, Copy, Debug)]
pub struct TypeFormPart {
    /// The `equals` or `compare` function of the part's trait.
    pub member: CallableInstanceData,
    /// The constraint that the part's implementation satisfies, such as `T: Equatable<T>`.
    pub requirement: ImplementationRequirementKey,
}

/// Builds the body of a built-in `equals` or `compare` for a nullable type, an array, a slice, a box, a borrow or a
/// tuple. The body compares the parts from left to right through `parts` and stops at the first pair that decides the
/// result. `compare` returns no value as soon as a pair has no order. A tuple has one part for each element, and every
/// other type form has one part. A box reaches its contents through `owned_borrow`, its storage policy's shared
/// borrow.
#[expect(
    clippy::too_many_arguments,
    reason = "the body joins the semantic stores, its checked callable types, its target, the part it compares and the \
              storage borrow of a box"
)]
pub fn lower_type_form_comparison(
    values: &SemanticValueStore,
    symbols: &AvailableCompilerKnownSymbols,
    unit: MirUnitId,
    callable: CallableInstanceData,
    hook: ImplementationHook,
    parameters: &[TypeId],
    result: TypeId,
    target: &MirTargetContract,
    parts: &[TypeFormPart],
    owned_borrow: Option<StorageProtocolCall>,
) -> Result<MirUnit, SyntheticLoweringError> {
    let source = MirSourceAnchor::CompilerProvidedCallable(callable.definition());

    let mut builder = MirUnitBuilder::for_compiler_provided_callable(
        bray_mir_construction::MirConstructionCapability::obtain(),
        unit,
        callable.definition(),
        target.clone(),
    );

    let entry = builder
        .push_block(source.clone(), MirBlockKind::Ordinary)
        .map_err(SyntheticLoweringError::Capacity)?;

    let [left, right] = <[TypeId; 2]>::try_from(parameters).expect("a type form comparison has two operands");

    let [left, right] = [(0, left), (1, right)].map(|(ordinal, ty)| {
        builder
            .push_storage(source.clone(), MirStorageKind::Parameter(ordinal), ty)
            .map(|storage| MirPlace::new(storage, [], ty))
            .map_err(SyntheticLoweringError::Capacity)
    });

    let representation = |role| {
        let symbol = symbols
            .representation_symbol::<StructSymbolId>(role)
            .unwrap_or_else(|| panic!("a type form comparison has the {role:?} representation"));

        values
            .intern_non_generic_named_type(NamedTypeSymbolId::Struct(symbol))
            .map_err(SyntheticLoweringError::SemanticValue)
    };

    let ordering = match hook {
        ImplementationHook::TypeFormEquals => None,
        ImplementationHook::TypeFormCompare => {
            let TypeData::Nullable(ty) = values.type_data(result) else {
                panic!("a comparison returns `Ordering?`, not {result:?}");
            };

            let representation = symbols
                .ordering_representation()
                .expect("a comparison body has the `Ordering` representation");

            Some((representation, *ty))
        }
        _ => panic!("{hook:?} isn't a type form comparison"),
    };

    let mut body = Body {
        builder: &mut builder,
        values,
        source,
        boolean: representation(RepresentationRole::ScalarBool)?,
        length: representation(RepresentationRole::ScalarUsize)?,
        report: representation(RepresentationRole::PanicReport)?,
        result,
        ordering,
        parts,
        owned_borrow,
    };

    body.lower(entry, left?, right?)?;

    Ok(builder.finish(entry))
}

/// What a comparison returns when it ends without calling the part again.
#[derive(Clone, Copy)]
enum Decided {
    /// The operands are equal: `true` from `equals`, `Equal` from `compare`.
    Equal,
    /// The left operand comes first: `false` from `equals`, `Less` from `compare`.
    Less,
    /// The left operand comes last: `false` from `equals`, `Greater` from `compare`.
    Greater,
}

struct Body<'a> {
    builder: &'a mut MirUnitBuilder,
    values: &'a SemanticValueStore,
    source: MirSourceAnchor,
    boolean: TypeId,
    length: TypeId,
    report: TypeId,
    result: TypeId,
    /// The `Ordering` representation and type for `compare`, and nothing for `equals`.
    ordering: Option<(CompilerKnownOrderingRepresentation, TypeId)>,
    parts: &'a [TypeFormPart],
    /// The storage policy's shared borrow for a box, and nothing for every other type form.
    owned_borrow: Option<StorageProtocolCall>,
}

impl Body<'_> {
    fn lower(&mut self, entry: MirBlockId, left: MirPlace, right: MirPlace) -> Result<(), SyntheticLoweringError> {
        let [left_form, right_form] = [&left, &right].map(|place| self.borrowed(place.ty()));

        match (self.values.type_data(left_form), self.values.type_data(right_form)) {
            (TypeData::Borrow { target: left_part, .. }, TypeData::Borrow { target: right_part, .. }) => {
                let left_value = left.project(MirProjectionKind::Dereference, left_form);
                let right_value = right.project(MirProjectionKind::Dereference, right_form);

                let parts = [
                    left_value.project(MirProjectionKind::Dereference, *left_part),
                    right_value.project(MirProjectionKind::Dereference, *right_part),
                ];

                let (block, value) = self.call_part(entry, self.part(), parts)?;

                self.ret(block, value);

                Ok(())
            }
            (TypeData::OwnedIndirection { .. }, TypeData::OwnedIndirection { .. }) => {
                let call = self
                    .owned_borrow
                    .expect("a box comparison reaches the contents through the storage policy");

                let [left_value, right_value] = [(&left, left_form), (&right, right_form)].map(|(operand, form)| {
                    let owner = operand.project(MirProjectionKind::Dereference, form);

                    crate::lowering::reach_owned_target(
                        self.builder,
                        self.values,
                        entry,
                        &self.source,
                        &owner,
                        call,
                        None,
                    )
                    .map_err(SyntheticLoweringError::Capacity)
                });

                let (block, value) = self.call_part(entry, self.part(), [left_value?, right_value?])?;

                self.ret(block, value);

                Ok(())
            }
            (TypeData::Tuple(left_elements), TypeData::Tuple(right_elements)) => {
                self.lower_tuple(entry, [left, right], [left_elements, right_elements])
            }
            (TypeData::Nullable(left_part), TypeData::Nullable(right_part)) => {
                let parts = [
                    left.project(MirProjectionKind::Dereference, left_form)
                        .project(MirProjectionKind::NullableValue, *left_part),
                    right
                        .project(MirProjectionKind::Dereference, right_form)
                        .project(MirProjectionKind::NullableValue, *right_part),
                ];

                self.lower_nullable(entry, [left, right], parts)
            }
            (
                TypeData::Array { element: left_part, .. } | TypeData::Slice(left_part),
                TypeData::Array { element: right_part, .. } | TypeData::Slice(right_part),
            ) => self.lower_sequence(entry, [left, right], [*left_part, *right_part]),
            (left, right) => panic!("a type form comparison compares two type forms, not {left:?} and {right:?}"),
        }
    }

    /// An absent value comes before every present value, and two present values compare by their contents.
    fn lower_nullable(
        &mut self,
        entry: MirBlockId,
        operands: [MirPlace; 2],
        parts: [MirPlace; 2],
    ) -> Result<(), SyntheticLoweringError> {
        let [left, right] = operands.map(|operand| {
            let ty = operand.ty();
            let nullable = self.borrowed(ty);

            MirOperationKind::NullableQuery(MirNullableQuery::new(
                MirNullableQueryKind::IsPresent,
                MirOperand::Copy(operand),
                ty,
                nullable,
                self.boolean,
            ))
        });

        let left = self.value(entry, left, self.boolean)?;
        let right = self.value(entry, right, self.boolean)?;
        let right = self.store(entry, right, self.boolean)?;

        let [left_present, left_absent] = self.branch(entry, left)?;

        let [both_present, only_left] = self.branch(left_present, MirOperand::Copy(right.clone()))?;

        let [only_right, both_absent] = self.branch(left_absent, MirOperand::Copy(right))?;

        let (block, value) = self.call_part(both_present, self.part(), parts)?;

        self.ret(block, value);
        self.decide(only_left, Decided::Greater)?;
        self.decide(only_right, Decided::Less)?;

        self.decide(both_absent, Decided::Equal)
    }

    /// Compares the elements by position. When every pair the sequences share is equal, the shorter sequence comes
    /// first.
    fn lower_sequence(
        &mut self,
        entry: MirBlockId,
        operands: [MirPlace; 2],
        elements: [TypeId; 2],
    ) -> Result<(), SyntheticLoweringError> {
        let [left_length, right_length] = operands.clone().map(|operand| {
            let ty = operand.ty();

            MirOperationKind::Memory(Box::new(MirMemoryOperation::new(
                CheckedMemoryOperationKind::SequenceLength,
                [MirOperand::Copy(operand)],
                [ty],
                Some(self.length),
            )))
        });

        let left_length = self.value(entry, left_length, self.length)?;
        let left_length = self.store(entry, left_length, self.length)?;
        let right_length = self.value(entry, right_length, self.length)?;
        let right_length = self.store(entry, right_length, self.length)?;

        // Sequences of different lengths are unequal, so `equals` compares no element of them.
        let entry = if self.ordering.is_none() {
            let same = self.value(
                entry,
                MirOperationKind::Binary {
                    operator: MirBinaryOperator::Equal,
                    left: MirOperand::Copy(left_length.clone()),
                    right: MirOperand::Copy(right_length.clone()),
                },
                self.boolean,
            )?;

            let [same, different] = self.branch(entry, same)?;

            self.decide(different, Decided::Less)?;

            same
        } else {
            entry
        };

        let zero = self.integer(0)?;
        let one = self.integer(1)?;

        let header = self.block()?;

        let index = self
            .builder
            .push_block_parameter(header, self.source.clone(), self.length)
            .map_err(SyntheticLoweringError::Capacity)?;

        let index = self.store(header, MirOperand::Value(index), self.length)?;

        self.builder.set_terminator(
            entry,
            self.source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(header, [zero])),
        );

        let within_left = self.less(header, MirOperand::Copy(index.clone()), MirOperand::Copy(left_length.clone()))?;

        let [left_element, done] = self.branch(header, within_left)?;

        let within_right = self.less(
            left_element,
            MirOperand::Copy(index.clone()),
            MirOperand::Copy(right_length.clone()),
        )?;

        let body = self.block()?;

        self.builder.set_terminator(
            left_element,
            self.source.clone(),
            MirTerminatorKind::Branch {
                condition: within_right,
                then_edge: MirEdge::new(body, []),
                else_edge: MirEdge::new(done, []),
            },
        );

        let parts = [0, 1].map(|side| {
            let operand: &MirPlace = &operands[side];
            let sequence = self.borrowed(operand.ty());

            operand
                .project(MirProjectionKind::Dereference, sequence)
                .project(MirProjectionKind::Index(MirOperand::Copy(index.clone())), elements[side])
        });

        let (block, value) = self.call_part(body, self.part(), parts)?;

        let next = self.continue_when_equal(block, value)?;

        let following = self.value(
            next,
            MirOperationKind::Binary {
                operator: MirBinaryOperator::Add,
                left: MirOperand::Copy(index),
                right: one,
            },
            self.length,
        )?;

        self.builder.set_terminator(
            next,
            self.source.clone(),
            MirTerminatorKind::Goto(MirEdge::new(header, [following])),
        );

        // Every shared pair is equal, so the lengths decide.
        let shorter = self.less(
            done,
            MirOperand::Copy(left_length.clone()),
            MirOperand::Copy(right_length.clone()),
        )?;

        let [shorter, not_shorter] = self.branch(done, shorter)?;

        let longer = self.less(not_shorter, MirOperand::Copy(right_length), MirOperand::Copy(left_length))?;

        let [longer, same] = self.branch(not_shorter, longer)?;

        self.decide(shorter, Decided::Less)?;
        self.decide(longer, Decided::Greater)?;

        self.decide(same, Decided::Equal)
    }

    /// Compares the elements by position.
    fn lower_tuple(
        &mut self,
        entry: MirBlockId,
        operands: [MirPlace; 2],
        elements: [&[TypeId]; 2],
    ) -> Result<(), SyntheticLoweringError> {
        assert!(
            elements[0].len() == self.parts.len() && elements[1].len() == self.parts.len(),
            "a tuple comparison has one part for each pair of elements"
        );

        let mut block = entry;

        for (position, part) in self.parts.iter().copied().enumerate() {
            let field = u32::try_from(position).expect("a tuple position fits in u32");

            let places = [0, 1].map(|side| {
                let operand: &MirPlace = &operands[side];
                let tuple = self.borrowed(operand.ty());

                operand
                    .project(MirProjectionKind::Dereference, tuple)
                    .project(MirProjectionKind::TupleField(field), elements[side][position])
            });

            let (completed, value) = self.call_part(block, part, places)?;

            block = self.continue_when_equal(completed, value)?;
        }

        self.decide(block, Decided::Equal)
    }

    /// The one part of a type form other than a tuple.
    fn part(&self) -> TypeFormPart {
        let [part] = self.parts else {
            panic!("a type form other than a tuple has one part, not {:?}", self.parts);
        };

        *part
    }

    /// Calls the part's `equals` or `compare` on borrows of two part places, and forwards a panic or cancellation of
    /// the call. Returns the block where the call completed and its result.
    fn call_part(
        &mut self,
        block: MirBlockId,
        part: TypeFormPart,
        parts: [MirPlace; 2],
    ) -> Result<(MirBlockId, MirOperand), SyntheticLoweringError> {
        let [left, right] = parts.map(|place| {
            let borrow = self
                .values
                .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: place.ty() })
                .map_err(SyntheticLoweringError::SemanticValue)?;

            self.value(block, MirOperationKind::Borrow { kind: BorrowKind::Shared, place }, borrow)
        });

        let call = MirCall::protocol(
            MirCallTarget::Direct(MirCallableReference::new(part.member, CallableAbi::Bray)),
            BoundCallResult::Immediate(self.result),
            [left?, right?],
            [],
        )
        .with_trait_dispatch(part.requirement);

        let value = self.value(block, MirOperationKind::Call(Box::new(call)), self.result)?;

        let completed = self.block()?;

        let result = self
            .builder
            .push_block_parameter(completed, self.source.clone(), self.result)
            .map_err(SyntheticLoweringError::Capacity)?;

        let report = self
            .builder
            .push_storage(self.source.clone(), MirStorageKind::Temporary, self.report)
            .map_err(SyntheticLoweringError::Capacity)?;

        let report = MirPlace::new(report, [], self.report);

        let panicked = self.block()?;
        let cancelled = self.block()?;

        self.builder.set_terminator(
            block,
            self.source.clone(),
            MirTerminatorKind::CheckCallOutcome {
                completed: MirEdge::new(completed, [value]),
                panicked: MirCallReportEdge::new(MirEdge::new(panicked, []), report.clone()),
                cancelled: MirCallReportEdge::new(MirEdge::new(cancelled, []), report.clone()),
                returned_input: None,
            },
        );

        let runtime = MirRuntimeReference::new(RuntimeAbiRole::PanicPropagation, self.builder.target().runtime_abi());

        self.builder.set_terminator(
            panicked,
            self.source.clone(),
            MirTerminatorKind::PropagatePanic { report: MirOperand::Move(report.clone()), runtime },
        );

        self.builder.set_terminator(
            cancelled,
            self.source.clone(),
            MirTerminatorKind::PropagateCancellation { report: MirOperand::Move(report), runtime },
        );

        Ok((completed, MirOperand::Value(result)))
    }

    /// Returns `value` unless it says that the pair is equal, and otherwise continues at the returned block.
    fn continue_when_equal(
        &mut self,
        block: MirBlockId,
        value: MirOperand,
    ) -> Result<MirBlockId, SyntheticLoweringError> {
        let Some((ordering, ordering_type)) = self.ordering else {
            let [equal, unequal] = self.branch(block, value)?;

            self.decide(unequal, Decided::Less)?;

            return Ok(equal);
        };

        let order = self.store(block, value, self.result)?;
        let present = self.block()?;
        let next = self.block()?;
        let decided = self.block()?;

        self.builder.set_terminator(
            block,
            self.source.clone(),
            MirTerminatorKind::PatternBranch {
                subject: MirOperand::Copy(order.clone()),
                predicate: MirPatternPredicate::NullablePresent,
                matched: MirEdge::new(present, []),
                unmatched: MirEdge::new(decided, []),
            },
        );

        self.builder.set_terminator(
            present,
            self.source.clone(),
            MirTerminatorKind::PatternBranch {
                subject: MirOperand::Copy(order.project(MirProjectionKind::NullableValue, ordering_type)),
                predicate: MirPatternPredicate::ActiveUnionVariant(ordering.equal_variant()),
                matched: MirEdge::new(next, []),
                unmatched: MirEdge::new(decided, []),
            },
        );

        self.ret(decided, MirOperand::Copy(order));

        Ok(next)
    }

    /// Ends `block` by returning the result that `decided` stands for.
    fn decide(&mut self, block: MirBlockId, decided: Decided) -> Result<(), SyntheticLoweringError> {
        let Some((ordering, ordering_type)) = self.ordering else {
            let value = self
                .values
                .intern_constant_value(ConstantValueData::new(
                    self.boolean,
                    ConstantValueKind::Boolean(matches!(decided, Decided::Equal)),
                ))
                .map_err(SyntheticLoweringError::SemanticValue)?;

            self.ret(block, MirOperand::Constant { value, ty: self.boolean });

            return Ok(());
        };

        let variant: UnionVariantSymbolId = match decided {
            Decided::Equal => ordering.equal_variant(),
            Decided::Less => ordering.less_variant(),
            Decided::Greater => ordering.greater_variant(),
        };

        let variant = self.value(
            block,
            MirOperationKind::Construct(MirConstruction::new(ConstructionTarget::UnionVariant(variant), [])),
            ordering_type,
        )?;

        let present = self.value(
            block,
            MirOperationKind::Aggregate(MirAggregate::new(MirAggregateKind::NullablePresent, [variant])),
            self.result,
        )?;

        self.ret(block, present);

        Ok(())
    }

    /// Ends `block` with a branch on `condition` and returns the blocks for `true` and `false`.
    fn branch(&mut self, block: MirBlockId, condition: MirOperand) -> Result<[MirBlockId; 2], SyntheticLoweringError> {
        let holds = self.block()?;
        let fails = self.block()?;

        self.builder.set_terminator(
            block,
            self.source.clone(),
            MirTerminatorKind::Branch {
                condition,
                then_edge: MirEdge::new(holds, []),
                else_edge: MirEdge::new(fails, []),
            },
        );

        Ok([holds, fails])
    }

    fn less(
        &mut self,
        block: MirBlockId,
        left: MirOperand,
        right: MirOperand,
    ) -> Result<MirOperand, SyntheticLoweringError> {
        self.value(
            block,
            MirOperationKind::Binary { operator: MirBinaryOperator::LessThan, left, right },
            self.boolean,
        )
    }

    fn integer(&self, value: u64) -> Result<MirOperand, SyntheticLoweringError> {
        crate::operand::integer_constant(self.values, self.length, value).map_err(SyntheticLoweringError::SemanticValue)
    }

    fn ret(&mut self, block: MirBlockId, value: MirOperand) {
        self.builder
            .set_terminator(block, self.source.clone(), MirTerminatorKind::Return { value: Some(value) });
    }

    fn block(&mut self) -> Result<MirBlockId, SyntheticLoweringError> {
        self.builder
            .push_block(self.source.clone(), MirBlockKind::Ordinary)
            .map_err(SyntheticLoweringError::Capacity)
    }

    fn value(
        &mut self,
        block: MirBlockId,
        operation: MirOperationKind,
        ty: TypeId,
    ) -> Result<MirOperand, SyntheticLoweringError> {
        let commit = self
            .builder
            .push_operation(block, self.source.clone(), operation, Some(ty))
            .map_err(SyntheticLoweringError::Capacity)?;

        Ok(MirOperand::Value(
            commit.result().expect("a type form comparison operation has its value"),
        ))
    }

    /// Keeps `value` in a temporary, so later blocks can read it.
    fn store(&mut self, block: MirBlockId, value: MirOperand, ty: TypeId) -> Result<MirPlace, SyntheticLoweringError> {
        let storage = self
            .builder
            .push_storage(self.source.clone(), MirStorageKind::Temporary, ty)
            .map_err(SyntheticLoweringError::Capacity)?;

        let place = MirPlace::new(storage, [], ty);

        self.builder
            .push_operation(
                block,
                self.source.clone(),
                MirOperationKind::Store {
                    kind: MirStoreKind::Initialize,
                    destination: place.clone(),
                    value,
                },
                None,
            )
            .map_err(SyntheticLoweringError::Capacity)?;

        Ok(place)
    }

    /// Returns the type that an operand borrows. Each operand of a comparison is a shared borrow.
    fn borrowed(&self, ty: TypeId) -> TypeId {
        let TypeData::Borrow { target, .. } = self.values.type_data(ty) else {
            panic!("a type form comparison borrows its operands, not {ty:?}");
        };

        *target
    }
}
