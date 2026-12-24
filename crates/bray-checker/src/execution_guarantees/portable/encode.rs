use std::collections::HashMap;
use std::sync::Arc;

use bray_bound_tree::BoundReferenceTarget;
use bray_symbols::{
    ConstantBinaryOperation, ConstantProjection, ConstantProjectionKind, ConstantTermData, ConstantTermId,
    ConstantUnaryOperation, ConstantValueData, ConstantValueKind, SemanticValueStore, SemanticValueStoreError,
    SymbolOrdinal, TargetSizedIntegerType, TypeData, TypeId,
};

use crate::constant::operator::{binary_term_operation, unary_term_operation};
use crate::execution_guarantees::{
    ExecutionCallee, ExecutionCondition, ExecutionConditionKind as K, ExecutionDescriptorKind, ValueName, ValueOrigin,
};

/// Encodes execution conditions using the existing portable constant-term representation.
/// Inputs use receiver-first ordinals, with the result following the last input.
/// Unsupported or runtime-dependent meaning cannot become portable evidence.
pub fn execution_condition_term(
    values: &SemanticValueStore,
    condition: &ExecutionCondition,
    inputs: &[BoundReferenceTarget],
    boolean_type: TypeId,
) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
    ConditionEncoder {
        values,
        inputs,
        boolean_type,
        names: None,
        terms: HashMap::new(),
    }
    .encode(condition)
}

/// Encodes conditions that share parts.
pub(crate) struct ConditionEncoder<'a> {
    values: &'a SemanticValueStore,
    inputs: &'a [BoundReferenceTarget],
    boolean_type: TypeId,
    /// Only conditions that a MIR body establishes speak of its values.
    names: Option<BodyNames>,
    terms: HashMap<ExecutionCondition, Option<ConstantTermId>>,
}

/// The terms of the values and the path conditions of a MIR body.
#[derive(Default)]
struct BodyNames {
    /// What each input held when the body started.
    inputs: HashMap<ExecutionCondition, SymbolOrdinal>,
    unnamed: u32,
    /// The values that the body builds from parts. What their parts hold still has to be said.
    built: Vec<(ConstantTermId, ExecutionCondition)>,
}

impl<'a> ConditionEncoder<'a> {
    /// Encodes conditions that a MIR body establishes. `inputs` has what its inputs held when it started.
    pub(crate) fn for_body(
        values: &'a SemanticValueStore,
        boolean_type: TypeId,
        inputs: impl IntoIterator<Item = ExecutionCondition>,
    ) -> Self {
        let inputs = inputs
            .into_iter()
            .zip(0..)
            .map(|(input, ordinal)| (input, SymbolOrdinal::new(ordinal)))
            .collect();

        Self {
            values,
            inputs: &[],
            boolean_type,
            names: Some(BodyNames { inputs, ..BodyNames::default() }),
            terms: HashMap::new(),
        }
    }

    pub(crate) const fn boolean_type(&self) -> TypeId {
        self.boolean_type
    }

    /// Returns a term for a value of the body that no other term names.
    pub(crate) fn unnamed(&mut self, ty: TypeId) -> Result<ConstantTermId, SemanticValueStoreError> {
        let names = self.names.as_mut().expect("only conditions of a body speak of its values");
        let ordinal = SymbolOrdinal::new(names.unnamed);

        names.unnamed += 1;

        self.values.intern_constant_term(ConstantTermData::Unnamed { ordinal, ty })
    }

    /// Returns what the parts of the values hold that the body builds and that the encoded conditions speak of.
    pub(crate) fn built(&mut self) -> Result<Vec<ConstantTermId>, SemanticValueStoreError> {
        let mut found = Vec::new();

        // A part can be such a value again.
        while let Some((subject, built)) = self.names.as_mut().and_then(|names| names.built.pop()) {
            let mut value = &built;

            loop {
                value = match value.kind() {
                    K::Constructed(base, parts) => {
                        for (part, held) in parts.iter() {
                            let Some(part) = crate::storage::constant_projection(*part) else {
                                continue;
                            };

                            let Some(right) = self.encode(held)? else {
                                continue;
                            };

                            let part = ConstantTermData::Projection(ConstantProjection::new(subject, part));
                            let mut left = self.values.intern_constant_term(part)?;

                            if held.names_owner() {
                                left = self.owner(left)?;
                            }

                            found.push(self.same(left, right)?);
                        }

                        base
                    }
                    K::Tagged(variant, value) => {
                        let test = ConstantTermData::VariantTest { subject, variant: *variant };

                        found.push(self.values.intern_constant_term(test)?);

                        value
                    }
                    _ => break,
                };
            }
        }

        Ok(found)
    }

    fn same(&self, left: ConstantTermId, right: ConstantTermId) -> Result<ConstantTermId, SemanticValueStoreError> {
        self.values.intern_constant_term(ConstantTermData::Binary {
            operation: ConstantBinaryOperation::Same,
            left,
            right,
        })
    }

    /// Returns a term that speaks of a value itself, and not only of what it contains.
    fn owner(&self, operand: ConstantTermId) -> Result<ConstantTermId, SemanticValueStoreError> {
        self.values.intern_constant_term(ConstantTermData::Unary {
            operation: ConstantUnaryOperation::OwnerObservation,
            operand,
        })
    }

    /// Returns the term of a value or a path condition of the body.
    fn encode_name(
        &mut self,
        condition: &ExecutionCondition,
    ) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
        let names = self.names.as_ref().expect("only conditions of a body speak of its values");

        if let Some(input) = names.inputs.get(condition) {
            let operand = self.values.intern_constant_term(ConstantTermData::CallableArgument(*input))?;

            return before_call(self.values, operand).map(Some);
        }

        let mut value = condition;

        let ty = loop {
            match value.kind() {
                K::JoinPath(_) => break self.boolean_type,
                K::BodyValue(_, ty) | K::BodyOwner(_, ty) => break *ty,
                K::Constructed(base, _) | K::Tagged(_, base) => value = base,
                _ => return Ok(None),
            }
        };

        let mut term = self.unnamed(ty)?;

        if matches!(condition.kind(), K::Constructed(..) | K::Tagged(..)) {
            self.names
                .as_mut()
                .expect("the body has names")
                .built
                .push((term, condition.clone()));
        }

        if condition.names_owner() {
            term = self.owner(term)?;
        }

        Ok(Some(term))
    }

    /// Encodes each part once, even when the conditions use it many times.
    pub(crate) fn encode(
        &mut self,
        condition: &ExecutionCondition,
    ) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
        if let Some(term) = self.terms.get(condition) {
            return Ok(*term);
        }

        let term = self.encode_part(condition)?;

        self.terms.insert(condition.clone(), term);

        Ok(term)
    }

    fn encode_all(
        &mut self,
        conditions: &[ExecutionCondition],
    ) -> Result<Option<Vec<ConstantTermId>>, SemanticValueStoreError> {
        conditions.iter().map(|condition| self.encode(condition)).collect()
    }

    fn encode_unary(
        &mut self,
        operation: ConstantUnaryOperation,
        operand: &ExecutionCondition,
    ) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
        let Some(operand) = self.encode(operand)? else {
            return Ok(None);
        };

        self.values
            .intern_constant_term(ConstantTermData::Unary { operation, operand })
            .map(Some)
    }

    fn encode_part(
        &mut self,
        condition: &ExecutionCondition,
    ) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
        let values = self.values;

        let data = match condition.kind() {
            K::Boolean(value) => ConstantTermData::Value(values.intern_constant_value(ConstantValueData::new(
                self.boolean_type,
                ConstantValueKind::Boolean(*value),
            ))?),
            // The exact integer of a target-sized literal, which keeps its integer apart from the target's width.
            K::Literal(value)
                if let TypeData::ExactInteger { signed, .. } = values.type_data(value.ty())
                    && let ConstantValueKind::Integer(integer) = value.kind() =>
            {
                ConstantTermData::IntegerLiteral {
                    ty: if *signed {
                        TargetSizedIntegerType::Isize
                    } else {
                        TargetSizedIntegerType::Usize
                    },
                    value: integer.clone(),
                }
            }
            K::Literal(value) => {
                // The semantic store owns the immutable literal independently of this condition.
                ConstantTermData::Value(values.intern_constant_value(value.as_ref().clone())?)
            }
            K::Input(name) => return encode_input(values, name, self.inputs),
            K::BodyValue(..) | K::JoinPath(_) | K::Constructed(..) | K::Tagged(..) if self.names.is_some() => {
                return self.encode_name(condition);
            }
            // What a value contains and whose it is go by one name.
            K::BodyOwner(..) if self.names.is_some() => {
                let Some(value) = self.encode(&condition.without_owners())? else {
                    return Ok(None);
                };

                return self.owner(value).map(Some);
            }
            K::BodyValue(..) | K::BodyOwner(..) => panic!("{condition:?} left the body that names it"),
            K::ValueAlias(left, right) if self.names.is_some() => {
                let one_owner = condition.names_owner();

                let mut encode = |side: &ExecutionCondition| {
                    let Some(term) = self.encode(side)? else {
                        return Ok(None);
                    };

                    // The result has no name in the body that says whose value it is.
                    if one_owner && !side.names_owner() {
                        self.owner(term).map(Some)
                    } else {
                        Ok(Some(term))
                    }
                };

                let (Some(left), Some(right)) = (encode(left)?, encode(right)?) else {
                    return Ok(None);
                };

                return self.same(left, right).map(Some);
            }
            K::Result => {
                let Ok(ordinal) = u32::try_from(self.inputs.len()) else {
                    return Ok(None);
                };

                ConstantTermData::CallableArgument(SymbolOrdinal::new(ordinal))
            }
            K::VariantTest(variant, subject) => {
                let Some(subject) = self.encode(subject)? else {
                    return Ok(None);
                };

                ConstantTermData::VariantTest { subject, variant: *variant }
            }
            K::Present(value) => {
                let Some(value) = self.encode(value)? else {
                    return Ok(None);
                };

                ConstantTermData::NullablePresent(value)
            }
            K::Descriptor(kind, value) => {
                let Some(operand) = self.encode(value)? else {
                    return Ok(None);
                };

                ConstantTermData::Unary {
                    operation: match kind {
                        ExecutionDescriptorKind::Reference => ConstantUnaryOperation::DescriptorObservation,
                        ExecutionDescriptorKind::Value => ConstantUnaryOperation::ValueDescriptorObservation,
                    },
                    operand,
                }
            }
            K::Borrowed(value) => return self.encode_unary(ConstantUnaryOperation::BorrowObservation, value),
            K::Entry { condition, captured: false } => {
                return self.encode_unary(ConstantUnaryOperation::EntryCondition, condition);
            }
            K::Entry { captured: true, .. } => return Ok(None),
            K::Trusted(value) => return self.encode_unary(ConstantUnaryOperation::PredicateTrust, value),
            K::Operation(operator, operands) => {
                let Some(terms) = self.encode_all(operands)? else {
                    return Ok(None);
                };

                match terms.as_slice() {
                    [operand] => {
                        let Some(operation) = unary_term_operation(*operator) else {
                            return Ok(None);
                        };

                        ConstantTermData::Unary { operation, operand: *operand }
                    }
                    [left, right] => {
                        let Some(operation) = binary_term_operation(*operator) else {
                            return Ok(None);
                        };

                        ConstantTermData::Binary { operation, left: *left, right: *right }
                    }
                    _ => return Ok(None),
                }
            }
            K::Call(callable, implementation, witnesses, arguments, returned) => {
                let Some(arguments) = self.encode_all(arguments)? else {
                    return Ok(None);
                };

                let call = match callable {
                    ExecutionCallee::Function(function) => ConstantTermData::call(
                        values.intern_callable_instance(*function)?,
                        *implementation,
                        witnesses.iter().copied(),
                        arguments,
                    ),
                    ExecutionCallee::Default(provider, substitution) => ConstantTermData::DefaultValue {
                        provider: *provider,
                        substitution: *substitution,
                        implementation: *implementation,
                        implementation_witnesses: Arc::clone(witnesses),
                        arguments: arguments.into(),
                    },
                };

                if let Some(returned) = returned {
                    let term = values.intern_constant_term(call)?;

                    return values
                        .intern_constant_term(ConstantTermData::typed(term, returned.ty))
                        .map(Some);
                }

                call
            }
            K::Predicate(predicate, arguments) => {
                let Some(arguments) = self.encode_all(arguments)? else {
                    return Ok(None);
                };

                ConstantTermData::PredicateCall { predicate: *predicate, arguments: arguments.into() }
            }
            K::Projection(field, value) => {
                let Some(value) = self.encode(value)? else {
                    return Ok(None);
                };

                let Some(field) = crate::storage::constant_projection(*field) else {
                    return Ok(None);
                };

                return values
                    .intern_constant_term(ConstantTermData::Projection(ConstantProjection::new(value, field)))
                    .map(Some);
            }
            K::Element(sequence, index) => {
                let (Some(sequence), Some(index)) = (self.encode(sequence)?, self.encode(index)?) else {
                    return Ok(None);
                };

                ConstantTermData::Projection(ConstantProjection::new(
                    sequence,
                    ConstantProjectionKind::ArrayElement(index),
                ))
            }
            K::Slice { sequence, start, end } => {
                let Some(sequence) = self.encode(sequence)? else {
                    return Ok(None);
                };

                let mut bounds = [None, None];

                for (bound, value) in bounds.iter_mut().zip([start, end]) {
                    if let Some(value) = value {
                        let Some(value) = self.encode(value)? else {
                            return Ok(None);
                        };

                        *bound = Some(value);
                    }
                }

                let [lower, upper] = bounds;

                ConstantTermData::Projection(ConstantProjection::new(
                    sequence,
                    ConstantProjectionKind::ArraySlice { lower, upper },
                ))
            }
            K::Every { position, start, end, condition } => {
                let (start, end, condition) = position.without_subtraction(start, end, condition);

                let Some(parts) = self.encode_all(&[start, end, condition])? else {
                    return Ok(None);
                };

                ConstantTermData::Every {
                    position: SymbolOrdinal::new(position.level),
                    ty: position.ty,
                    start: parts[0],
                    end: parts[1],
                    condition: parts[2],
                }
            }
            K::Position(position) => ConstantTermData::Position {
                position: SymbolOrdinal::new(position.level),
                ty: position.ty,
            },
            K::Unknown
            | K::ValueAlias(_, _)
            | K::Updated { .. }
            | K::Offset(_, _)
            | K::Repeated(_)
            | K::JoinPath(_)
            | K::Tagged(_, _)
            | K::Variant(_)
            | K::Constructed(_, _)
            | K::Observation { .. }
            | K::Expression(_)
            | K::Discriminant(_) => return Ok(None),
        };

        values.intern_constant_term(data).map(Some)
    }
}

/// Returns a term that speaks of the inputs as the call found them.
pub(crate) fn before_call(
    values: &SemanticValueStore,
    operand: ConstantTermId,
) -> Result<ConstantTermId, SemanticValueStoreError> {
    values.intern_constant_term(ConstantTermData::Unary {
        operation: ConstantUnaryOperation::EntryCondition,
        operand,
    })
}

fn encode_input(
    values: &SemanticValueStore,
    name: &ValueName,
    inputs: &[BoundReferenceTarget],
) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
    let mut term = if let ValueOrigin::Argument(ordinal) = name.root {
        values.intern_constant_term(ConstantTermData::CallableArgument(ordinal))?
    } else if let Some(term) = name.constant_term() {
        term
    } else if let Some(BoundReferenceTarget::Surface(bray_symbols::AnySymbolId::GenericConstParameter(parameter))) =
        name.reference()
    {
        values.intern_constant_term(ConstantTermData::Parameter(parameter))?
    } else {
        let reference = name.reference();
        let declared = reference.map(BoundReferenceTarget::declared);

        let Some(ordinal) = inputs
            .iter()
            .position(|input| Some(*input) == declared)
            .and_then(|index| u32::try_from(index).ok())
        else {
            return Ok(None);
        };

        let input = values.intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(ordinal)))?;

        if reference == declared {
            input
        } else {
            before_call(values, input)?
        }
    };

    for field in &*name.projections {
        let Some(field) = crate::storage::constant_projection(*field) else {
            return Ok(None);
        };

        term = values.intern_constant_term(ConstantTermData::Projection(ConstantProjection::new(term, field)))?;
    }

    Ok(Some(term))
}
