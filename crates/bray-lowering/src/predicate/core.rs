use std::collections::BTreeMap;
use std::sync::Arc;

use bray_bound_tree::{CheckedTemplate, CheckedTemplateInputKind, CheckedTemplateNodeId, CheckedTemplateOperation};
use bray_compiler_known::RepresentationRole;
use bray_ir::{
    MirBlockId, MirBlockKind, MirCall, MirHelperReference, MirOperand, MirOperationKind, MirPlace,
    MirPredicateReference, MirProjectionKind, MirSourceAnchor, MirStorageKind, MirTargetContract, MirTerminatorKind,
    MirUnit, MirUnitBuilder, MirUnitId, MirUnitKey, MirValueId,
};
use bray_symbols::{
    AnySymbolId, BorrowKind, ConstantTermId, ConstantValueId, GenericSubstitutionId, SymbolOrdinal, TypeData, TypeId,
};

use crate::{SyntheticLoweringContext, SyntheticLoweringError};

/// Resolves established checked semantics for generated observational predicate bodies.
pub trait PredicateLoweringContext: SyntheticLoweringContext {
    /// Returns the complete source or imported checked expression graph.
    fn predicate_template(&self, reference: &MirPredicateReference) -> Result<Arc<CheckedTemplate>, Self::Error>;
    /// Substitutes a type in the selected concrete predicate specialization.
    fn predicate_type(&self, ty: TypeId) -> Result<TypeId, Self::Error>;
    /// Materializes one compile-time-only term in the selected specialization.
    fn predicate_constant(&self, term: ConstantTermId) -> Result<ConstantValueId, Self::Error>;
    /// Resolves an already-selected named predicate with its readonly formal input types.
    fn predicate_application(
        &self,
        predicate: bray_symbols::PredicateInstanceData,
        inputs: Vec<MirOperand>,
    ) -> Result<(MirCall, Vec<TypeId>), Self::Error>;
    /// Resolves a declaration-owned constant or a closed generic constant input.
    fn predicate_declaration(
        &self,
        symbol: AnySymbolId,
        substitution: Option<GenericSubstitutionId>,
        ty: TypeId,
    ) -> Result<MirOperand, Self::Error>;
    /// Returns an established compiler-known implementation hook for a selected declaration.
    fn predicate_hook(
        &self,
        callable: bray_symbols::CallableInstanceData,
    ) -> Result<Option<bray_compiler_known::ImplementationHook>, Self::Error>;
    /// Returns a selected field's established declaration ordinal.
    fn predicate_input_ordinal(&self, field: bray_bound_tree::ConstructionInputId) -> Result<u32, Self::Error>;
    /// Reuses a term's selected callable and implementation.
    fn predicate_instance_call(
        &self,
        callable: bray_symbols::CallableInstanceData,
        implementation: Option<bray_symbols::CallImplementation>,
        implementation_witnesses: &[bray_symbols::ImplementationInstanceId],
        inputs: Vec<MirOperand>,
    ) -> Result<(MirCall, Vec<TypeId>), Self::Error>;
    /// Returns what a call of a trait member, or of a default value of one, reads from the table of a trait view.
    fn predicate_view_entry(&self, call: &MirCall) -> Result<Option<PredicateViewEntry>, Self::Error>;
    /// Evaluates the value that a call uses for an argument it omits.
    fn predicate_default_call(
        &self,
        provider: bray_symbols::DefaultValueProvider,
        substitution: bray_symbols::GenericSubstitutionId,
        implementation: Option<bray_symbols::CallImplementation>,
        implementation_witnesses: &[bray_symbols::ImplementationInstanceId],
        inputs: Vec<MirOperand>,
    ) -> Result<(MirCall, Vec<TypeId>), Self::Error>;
    /// Resolves an indexed slice's already-checked nullable bound parameter type.
    fn predicate_index_bound_type(
        &self,
        selected: &bray_bound_tree::CheckedTemplateIndexCall,
    ) -> Result<TypeId, Self::Error>;
    /// Resolves a declared projection after substituting its subject type.
    fn predicate_field_type(&self, subject: TypeId, field: bray_ir::MirFieldReference) -> Result<TypeId, Self::Error>;
    /// Concretizes the already-selected callable or predicate and optional implementation.
    fn predicate_call(
        &self,
        callable: AnySymbolId,
        substitution: GenericSubstitutionId,
        dispatch: Option<&bray_bound_tree::CheckedTemplateDispatch>,
        implementation_witnesses: &[(AnySymbolId, GenericSubstitutionId)],
        inputs: Vec<MirOperand>,
    ) -> Result<(MirCall, Vec<TypeId>), Self::Error>;
}

/// An entry of the table of a trait view.
#[derive(Clone, Copy, Debug)]
pub enum PredicateViewEntry {
    /// The function of a method, with the callable type of the method.
    Method {
        slot: SymbolOrdinal,
        ty: TypeId,
    },
    /// The function that evaluates the value of an omitted argument.
    Default {
        slot: SymbolOrdinal,
    },
}

pub(super) struct PredicateLowerer<'context, C: PredicateLoweringContext + ?Sized> {
    pub(super) context: &'context C,
    pub(super) template: Arc<CheckedTemplate>,
    pub(super) builder: MirUnitBuilder,
    pub(super) source: MirSourceAnchor,
    pub(super) boolean: TypeId,
    pub(super) inputs: Vec<Option<MirOperand>>,
    pub(super) private_homes: std::collections::BTreeSet<bray_ir::MirStorageId>,
    pub(super) temporary_nodes: Vec<Option<CheckedTemplateNodeId>>,
    pub(super) temporary_homes: BTreeMap<bray_bound_tree::CheckedTemplateTemporaryId, MirPlace>,
    pub(super) outputs: BTreeMap<CheckedTemplateNodeId, Vec<Option<MirOperand>>>,
    pub(super) inserted: Vec<CheckedTemplateNodeId>,
    pub(super) values: BTreeMap<CheckedTemplateNodeId, MirOperand>,
    pub(super) value_blocks: BTreeMap<MirValueId, MirBlockId>,
    pub(super) predecessors: BTreeMap<MirBlockId, Vec<MirBlockId>>,
    pub(super) forwarded: BTreeMap<MirBlockId, BTreeMap<MirValueId, MirValueId>>,
    pub(super) imports: BTreeMap<MirBlockId, Vec<MirValueId>>,
    /// The integers of the enclosing conditions about each integer of a range.
    pub(super) positions: BTreeMap<SymbolOrdinal, MirValueId>,
}

/// Returns the place of an input that a predicate reads through its borrow.
fn input_place<C: PredicateLoweringContext + ?Sized>(
    context: &C,
    builder: &mut MirUnitBuilder,
    source: &MirSourceAnchor,
    ordinal: u32,
    ty: TypeId,
) -> Result<MirPlace, C::Error> {
    let values = context.semantic_values();

    if !matches!(values.type_data(ty), TypeData::Slice(_) | TypeData::TraitView(_)) {
        let storage = builder
            .push_storage(source.clone(), MirStorageKind::BorrowedParameter(ordinal), ty)
            .map_err(capacity)?;

        return Ok(MirPlace::new(storage, [], ty));
    }

    // The borrow of a value without a fixed size also holds its length or its methods.
    let borrow = values
        .intern_type(TypeData::Borrow { kind: BorrowKind::Shared, target: ty })
        .map_err(SyntheticLoweringError::SemanticValue)?;

    let storage = builder
        .push_storage(source.clone(), MirStorageKind::Parameter(ordinal), borrow)
        .map_err(capacity)?;

    Ok(MirPlace::new(storage, [], borrow).project(MirProjectionKind::Dereference, ty))
}

/// Lowers a complete checked predicate into ordinary synchronous MIR over readonly inputs.
pub fn lower_predicate<C: PredicateLoweringContext + ?Sized>(
    context: &C,
    key: &bray_ir::MirPredicateKey,
    unit: MirUnitId,
    target: &MirTargetContract,
) -> Result<MirUnit, C::Error> {
    let reference = key.reference();

    let template = match reference {
        MirPredicateReference::Condition { condition, input_types } => {
            Arc::new(super::terms::condition_template(context, *condition, input_types)?)
        }
        _ => context.predicate_template(reference)?,
    };

    // The generated body and each source anchor retain the same shared semantic identity.
    let helper = MirHelperReference::Predicate(reference.clone());
    let source = MirSourceAnchor::generated_helper(helper.clone());

    let mut builder = MirUnitBuilder::for_generated_helper(
        bray_mir_construction::MirConstructionCapability::obtain(),
        unit,
        MirUnitKey::Predicate(key.clone()),
        helper,
        bray_ir::MirUnitKind::Synchronous,
        target.clone(),
    );

    let entry = builder.push_block(source.clone(), MirBlockKind::Ordinary).map_err(capacity)?;

    let boolean = context.representation_type(RepresentationRole::ScalarBool)?;
    let mut inputs = Vec::new();
    let mut ordinal = 0;

    // A contract entry's helper takes only the inputs that its entry reads, so a postcondition
    // check never borrows an owned parameter that the body moved.
    let clause = matches!(reference, MirPredicateReference::Clause { .. });

    let read = if clause {
        template.read_inputs()
    } else {
        vec![true; template.inputs().len()]
    };

    for (input, read) in template.inputs().iter().zip(read) {
        let ty = context.predicate_type(input.ty())?;

        let value = match input.kind() {
            CheckedTemplateInputKind::PostconditionResult if !clause => {
                panic!("only a contract entry's helper reads a postcondition result: {reference:?}")
            }
            CheckedTemplateInputKind::Receiver
            | CheckedTemplateInputKind::Parameter(_)
            | CheckedTemplateInputKind::PostconditionResult
                if !read =>
            {
                None
            }
            // A postcondition check borrows the result after the parameters.
            CheckedTemplateInputKind::Receiver
            | CheckedTemplateInputKind::Parameter(_)
            | CheckedTemplateInputKind::PostconditionResult => {
                let position = ordinal;

                ordinal += 1;

                Some(MirOperand::Copy(input_place(context, &mut builder, &source, position, ty)?))
            }
            CheckedTemplateInputKind::GenericConstant(symbol) => {
                Some(context.predicate_declaration(*symbol, None, ty)?)
            }
            CheckedTemplateInputKind::GenericType(_) => {
                // Type inputs occur in semantic substitutions, never runtime value expressions.
                None
            }
        };

        inputs.push(value);
    }

    let result = template.result();
    let mut temporary_nodes = vec![None; template.temporaries().len()];

    for (ordinal, node) in template.nodes().iter().enumerate() {
        if let CheckedTemplateOperation::Temporary(temporary) = node.operation() {
            temporary_nodes[usize::try_from(temporary.raw()).expect("checked temporary fits host")].get_or_insert(
                CheckedTemplateNodeId::new(u32::try_from(ordinal).expect("checked node fits its ID")),
            );
        }
    }

    let mut lowerer = PredicateLowerer {
        context,
        template,
        builder,
        source,
        boolean,
        inputs,
        private_homes: Default::default(),
        temporary_nodes,
        temporary_homes: Default::default(),
        outputs: BTreeMap::new(),
        inserted: Vec::new(),
        values: BTreeMap::new(),
        value_blocks: BTreeMap::new(),
        predecessors: BTreeMap::new(),
        forwarded: BTreeMap::new(),
        imports: BTreeMap::new(),
        positions: BTreeMap::new(),
    };

    let (block, value) = lowerer.node(entry, result)?;

    assert_eq!(
        lowerer.builder.operand_type(&value),
        boolean,
        "checked runtime predicate returns Boolean"
    );

    lowerer.terminate(block, MirTerminatorKind::Return { value: Some(value) })?;

    lowerer.finish_edges();

    Ok(lowerer.builder.finish(entry))
}

pub(super) fn capacity<E: From<SyntheticLoweringError>>(cause: bray_ir::MirCapacityError) -> E {
    SyntheticLoweringError::Capacity(cause).into()
}

impl<C: PredicateLoweringContext + ?Sized> PredicateLowerer<'_, C> {
    pub(in crate::predicate) fn integer(&self, ty: TypeId, value: u64) -> Result<MirOperand, C::Error> {
        crate::operand::integer_constant(self.context.semantic_values(), ty, value)
            .map_err(|cause| crate::SyntheticLoweringError::SemanticValue(cause).into())
    }

    pub(in crate::predicate) fn machine(
        &mut self,
        block: MirBlockId,
        operator: bray_ir::MirBinaryOperator,
        left: MirOperand,
        right: MirOperand,
        ty: TypeId,
    ) -> Result<MirOperand, C::Error> {
        self.value(block, MirOperationKind::Binary { operator, left, right }, ty)
    }

    pub(super) fn value(
        &mut self,
        block: MirBlockId,
        operation: MirOperationKind,
        ty: TypeId,
    ) -> Result<MirOperand, C::Error> {
        let operation = self.local_operation(block, operation)?;

        let result = self
            .builder
            .push_operation(block, self.source.clone(), operation, Some(ty))
            .map_err(capacity)?;

        let value = result
            .result()
            .expect("value-producing predicate operation retains its SSA result");

        self.value_blocks.insert(value, block);

        Ok(MirOperand::Value(value))
    }

    pub(super) fn node(
        &mut self,
        mut block: MirBlockId,
        id: CheckedTemplateNodeId,
    ) -> Result<(MirBlockId, MirOperand), C::Error> {
        if let Some(value) = self.values.get(&id) {
            // Reusing a dominating pure value preserves lazy branch evaluation.
            return Ok((block, value.clone()));
        }

        // Retain the small operation and shared child lists across recursive MIR construction.
        let node =
            self.template.nodes()[usize::try_from(id.raw()).expect("checked template index fits the host")].clone();

        let ty = self.context.predicate_type(node.ty())?;

        let (continued, value) = match node.operation() {
            CheckedTemplateOperation::LoopValue { .. } => {
                panic!("loop state is lowered only under its owning kernel")
            }
            operation @ CheckedTemplateOperation::Loop { .. } => self.loop_value(block, id, operation, ty)?,
            CheckedTemplateOperation::ArrayElement { .. } => {
                panic!("checked array element is lowered only under its transform binding")
            }
            CheckedTemplateOperation::ArrayTransform { subject, element, value } => {
                self.array_transform(block, *subject, *element, *value, ty)?
            }
            CheckedTemplateOperation::Unreachable => {
                panic!("excluded template value is lowered only as a terminating conditional alternative")
            }
            CheckedTemplateOperation::Input(input) => (
                block,
                self.inputs[usize::try_from(input.raw()).expect("checked input index fits the host")]
                    .as_ref()
                    .expect("runtime expression cannot read a type-only input")
                    .clone(),
            ),
            CheckedTemplateOperation::Sequence { before, value } => {
                let (continued, _) = self.node(block, *before)?;

                self.node(continued, *value)?
            }
            CheckedTemplateOperation::Update { subject, base, component, value } => {
                self.update(block, *subject, *base, *component, *value)?
            }
            CheckedTemplateOperation::StateAfter { operation, ordinal } => {
                let (block, _) = self.node(block, *operation)?;

                let value = self.outputs[operation]
                    [usize::try_from(*ordinal).expect("checked state ordinal fits host")]
                .clone()
                .expect("owner state is read only on its initialized path");

                (block, value)
            }
            CheckedTemplateOperation::Snapshot { value } => {
                let (continued, value) = self.node(block, *value)?;

                let value = if matches!(value, MirOperand::Copy(_) | MirOperand::Move(_)) {
                    let represented = self.builder.operand_type(&value);

                    self.value(
                        continued,
                        MirOperationKind::Convert {
                            operand: value,
                            conversion: bray_bound_tree::SelectedConversion::new(
                                represented,
                                represented,
                                bray_bound_tree::ConversionTarget::Identity,
                            ),
                        },
                        represented,
                    )?
                } else {
                    value
                };

                (continued, value)
            }
            CheckedTemplateOperation::Constant { term, .. } => self.term(block, *term, ty)?,
            CheckedTemplateOperation::Unary { operation, operand } => {
                let (continued, operand) = self.node(block, *operand)?;

                (continued, self.unary(continued, *operation, operand, ty)?)
            }
            CheckedTemplateOperation::MachineUnary { operation, operand } => {
                let (continued, operand) = self.node(block, *operand)?;

                (continued, self.machine_unary(continued, *operation, operand, ty)?)
            }
            CheckedTemplateOperation::MachineBinary { operation, left, right } => {
                let operand_type = self.context.predicate_type(
                    self.template.nodes()[usize::try_from(left.raw()).expect("checked operand fits host")].ty(),
                )?;

                let operand_type = self.context.semantic_values().unborrowed_type(operand_type);

                let (continued, left) = self.node(block, *left)?;

                let (continued, right) = self.node(continued, *right)?;

                self.machine_binary(continued, *operation, left, right, operand_type, ty)?
            }
            CheckedTemplateOperation::Binary {
                operation: bray_symbols::ConstantBinaryOperation::LogicalAnd,
                left,
                right,
            } => self.short_circuit(block, bray_bound_tree::CheckedTemplateShortCircuitKind::And, *left, *right)?,
            CheckedTemplateOperation::Binary {
                operation: bray_symbols::ConstantBinaryOperation::LogicalOr,
                left,
                right,
            } => self.short_circuit(block, bray_bound_tree::CheckedTemplateShortCircuitKind::Or, *left, *right)?,
            CheckedTemplateOperation::Binary { operation, left, right }
                if let Some((power_first, base, exponent, other)) =
                    super::arithmetic::power_comparison(*operation, *left, *right, |id: CheckedTemplateNodeId| {
                        match self.template.nodes()
                            [usize::try_from(id.raw()).expect("checked template index fits the host")]
                        .operation()
                        {
                            CheckedTemplateOperation::Binary {
                                operation: bray_symbols::ConstantBinaryOperation::Exponentiate,
                                left,
                                right,
                            } => Some((*left, *right)),
                            _ => None,
                        }
                    }) =>
            {
                let (continued, base) = self.node(block, base)?;

                let (continued, exponent) = self.node(continued, exponent)?;

                let (continued, other) = self.node(continued, other)?;

                self.compared_power(continued, *operation, power_first, (base, exponent), other, ty)?
            }
            CheckedTemplateOperation::Binary { operation, left, right } => {
                let (continued, left) = self.node(block, *left)?;

                let (continued, right) = self.node(continued, *right)?;

                self.binary(continued, *operation, left, right, ty)?
            }
            CheckedTemplateOperation::Conditional { condition, when_true, when_false, state_outputs } => {
                self.conditional(block, id, *condition, *when_true, *when_false, state_outputs, ty)?
            }
            CheckedTemplateOperation::ShortCircuit { kind, left, right } => {
                self.short_circuit(block, *kind, *left, *right)?
            }
            CheckedTemplateOperation::Call {
                callable,
                substitution,
                arguments,
                ordinals,
                state_inputs,
                memory: _,
                dispatch,
                implementation_witnesses,
            } => {
                let mut inputs = Vec::with_capacity(arguments.len());

                for argument in arguments.iter() {
                    let (continued, value) = self.node(block, *argument)?;

                    block = continued;
                    inputs.push(value);
                }

                let mut ordered = ordinals.iter().copied().zip(inputs).collect::<Vec<_>>();

                ordered.sort_by_key(|(ordinal, _)| *ordinal);

                let inputs = ordered.into_iter().map(|(_, value)| value).collect::<Vec<_>>();

                let states = state_inputs.as_ref().map(|ordinals| {
                    let mut states = vec![None; inputs.len()];

                    for ordinal in ordinals.iter() {
                        let index = usize::try_from(*ordinal).expect("checked input ordinal fits host");
                        let value = &inputs[index];

                        let MirOperand::Copy(place) = value else {
                            panic!("mutable observation input retains its private owner place: {value:?}");
                        };

                        assert!(
                            self.private_homes.contains(&place.storage()),
                            "observation mutates only its private owner storage"
                        );

                        states[index] = Some(value.clone());
                    }

                    states
                });

                let call = self.context.predicate_call(
                    *callable,
                    *substitution,
                    dispatch.as_ref(),
                    implementation_witnesses,
                    inputs,
                )?;

                let result = self.call(block, call)?;

                if let Some(states) = states {
                    self.outputs.insert(id, states);
                }

                result
            }
            CheckedTemplateOperation::Declaration { declaration, substitution, .. } => {
                (block, self.context.predicate_declaration(*declaration, *substitution, ty)?)
            }
            CheckedTemplateOperation::Convert { value, target } => {
                let (continued, value) = self.node(block, *value)?;

                let target = self.context.predicate_type(*target)?;

                (continued, self.convert(continued, value, target)?)
            }
            CheckedTemplateOperation::Temporary(temporary) => self.materialized(block, id, *temporary)?,
            operation => self.structural(block, operation, ty)?,
        };

        let value = if let Some(bits) = node.unsigned_integer_bits() {
            let exact = self
                .context
                .semantic_values()
                .intern_type(bray_symbols::TypeData::ExactInteger {
                    bits: std::num::NonZeroU16::new(u16::from(bits.get())).expect("checked width is nonzero"),
                    signed: false,
                })
                .map_err(crate::SyntheticLoweringError::SemanticValue)?;

            self.convert(continued, value, exact)?
        } else {
            value
        };

        // This invocation owns the memoized operand while its immutable place remains shared.
        self.values.insert(id, value.clone());
        self.inserted.push(id);

        Ok((continued, value))
    }
}
