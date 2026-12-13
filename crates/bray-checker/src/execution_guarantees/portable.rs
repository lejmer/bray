use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

use bray_bound_tree::BoundReferenceTarget;
use bray_symbols::{
    ConstantBinaryOperation, ConstantProjection, ConstantTermData, ConstantTermId, ConstantValueData,
    ConstantValueKind, PredicateInstanceData, SemanticValueStore, SemanticValueStoreError, SymbolOrdinal, TypeId,
};

use super::{ExecutionCondition, ExecutionConditionKind as K};
use crate::constant::operator::{binary_operator, binary_term_operation, unary_operator, unary_term_operation};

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
                            let left = self.values.intern_constant_term(part)?;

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
                K::BodyValue(_, ty) => break *ty,
                K::Constructed(base, _) | K::Tagged(_, base) => value = base,
                _ => return Ok(None),
            }
        };

        let term = self.unnamed(ty)?;

        if matches!(condition.kind(), K::Constructed(..) | K::Tagged(..)) {
            self.names
                .as_mut()
                .expect("the body has names")
                .built
                .push((term, condition.clone()));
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

    fn encode_part(
        &mut self,
        condition: &ExecutionCondition,
    ) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
        let values = self.values;

        let data = match condition.kind() {
            K::CapturedValue { value, .. } | K::DeferredValue { value, .. } => {
                return self.encode(value);
            }
            K::Boolean(value) => ConstantTermData::Value(values.intern_constant_value(ConstantValueData::new(
                self.boolean_type,
                ConstantValueKind::Boolean(*value),
            ))?),
            K::Literal(value) => {
                // The semantic store owns the immutable literal independently of this condition.
                ConstantTermData::Value(values.intern_constant_value(value.as_ref().clone())?)
            }
            K::Input(name) => {
                let super::ValueOrigin::Argument(ordinal) = name.root else {
                    return encode_input(values, name, self.inputs);
                };

                ConstantTermData::CallableArgument(ordinal)
            }
            K::BodyValue(..) | K::JoinPath(_) | K::Constructed(..) | K::Tagged(..) if self.names.is_some() => {
                return self.encode_name(condition);
            }
            K::BodyValue(..) | K::BodyOwner(..) => panic!("{condition:?} left the body that names it"),
            K::ValueAlias(left, right) if self.names.is_some() => {
                let (Some(left), Some(right)) = (self.encode(left)?, self.encode(right)?) else {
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
                        super::ExecutionDescriptorKind::Reference => {
                            bray_symbols::ConstantUnaryOperation::DescriptorObservation
                        }
                        super::ExecutionDescriptorKind::Value => {
                            bray_symbols::ConstantUnaryOperation::ValueDescriptorObservation
                        }
                    },
                    operand,
                }
            }
            K::Borrowed(value) => {
                let Some(operand) = self.encode(value)? else {
                    return Ok(None);
                };

                ConstantTermData::Unary {
                    operation: bray_symbols::ConstantUnaryOperation::BorrowObservation,
                    operand,
                }
            }
            K::Entry { condition, captured: false } => {
                let Some(operand) = self.encode(condition)? else {
                    return Ok(None);
                };

                ConstantTermData::Unary {
                    operation: bray_symbols::ConstantUnaryOperation::EntryCondition,
                    operand,
                }
            }
            K::Entry { captured: true, .. } => return Ok(None),
            K::Trusted(value) => {
                let Some(operand) = self.encode(value)? else {
                    return Ok(None);
                };

                ConstantTermData::Unary {
                    operation: bray_symbols::ConstantUnaryOperation::PredicateTrust,
                    operand,
                }
            }
            K::Operation(operator, operands) => {
                let terms = operands
                    .iter()
                    .map(|operand| self.encode(operand))
                    .collect::<Result<Option<Vec<_>>, _>>()?;

                let Some(terms) = terms else {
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
                let Some(arguments) = arguments
                    .iter()
                    .map(|argument| self.encode(argument))
                    .collect::<Result<Option<Vec<_>>, _>>()?
                else {
                    return Ok(None);
                };

                let call = ConstantTermData::call(
                    values.intern_callable_instance(*callable)?,
                    *implementation,
                    witnesses.iter().copied(),
                    arguments,
                );

                if let Some(returned) = returned {
                    let term = values.intern_constant_term(call)?;

                    return values
                        .intern_constant_term(ConstantTermData::typed(term, returned.ty))
                        .map(Some);
                }

                call
            }
            K::Predicate(predicate, substitution, arguments) => {
                let terms = arguments
                    .iter()
                    .map(|argument| self.encode(argument))
                    .collect::<Result<Option<Vec<_>>, _>>()?;

                let Some(arguments) = terms else {
                    return Ok(None);
                };

                ConstantTermData::PredicateCall {
                    predicate: bray_symbols::PredicateInstanceData::new(*predicate, *substitution),
                    arguments: arguments.into(),
                }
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
            K::Unknown
            | K::ValueAlias(_, _)
            | K::JoinPath(_)
            | K::StorageValue(_, _)
            | K::Tagged(_, _)
            | K::Variant(_)
            | K::Constructed(_, _)
            | K::Observation { .. }
            | K::Expression(_)
            | K::ScopedCapability(_)
            | K::PostState(_, _)
            | K::InitializedSnapshot(_, _, _)
            | K::Joined(..)
            | K::Discriminant(_)
            | K::ScalarValue(_) => return Ok(None),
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
        operation: bray_symbols::ConstantUnaryOperation::EntryCondition,
        operand,
    })
}

fn encode_input(
    values: &SemanticValueStore,
    name: &super::ValueName,
    inputs: &[BoundReferenceTarget],
) -> Result<Option<ConstantTermId>, SemanticValueStoreError> {
    let mut term = if let Some(term) = name.constant_term() {
        term
    } else if let Some(BoundReferenceTarget::Surface(bray_symbols::AnySymbolId::GenericConstParameter(parameter))) =
        name.reference()
    {
        values.intern_constant_term(ConstantTermData::Parameter(parameter))?
    } else {
        let Some(ordinal) = inputs
            .iter()
            .position(|input| Some(*input) == name.reference())
            .and_then(|index| u32::try_from(index).ok())
        else {
            return Ok(None);
        };

        values.intern_constant_term(ConstantTermData::CallableArgument(SymbolOrdinal::new(ordinal)))?
    };

    for field in &*name.projections {
        let Some(field) = crate::storage::constant_projection(*field) else {
            return Ok(None);
        };

        term = values.intern_constant_term(ConstantTermData::Projection(ConstantProjection::new(term, field)))?;
    }

    Ok(Some(term))
}

/// Restores a portable condition using the supplied callable's semantic input identities.
/// Unknown forms retain no proof meaning.
pub fn execution_condition_from_term(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[BoundReferenceTarget],
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    let inputs = inputs
        .iter()
        .copied()
        .map(|input| ExecutionCondition::new(crate::ExecutionConditionKind::Input(super::ValueName::from(input))))
        .collect::<Vec<_>>();

    decode_references(values, term, &inputs)
}

/// Restores predicates carried by an opaque callable type using positional input identities.
pub fn execution_condition_from_type_term(
    values: &SemanticValueStore,
    term: ConstantTermId,
    parameter_count: usize,
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    let inputs = (0..parameter_count)
        .map(|index| {
            ExecutionCondition::new(crate::ExecutionConditionKind::Input(super::ValueName::argument(
                SymbolOrdinal::new(u32::try_from(index).expect("checked callable parameter count must fit ordinals")),
            )))
        })
        .collect::<Vec<_>>();

    decode_references(values, term, &inputs)
}

/// Restores a condition over inputs that keep each reference apart from what it leads to.
pub(crate) fn decode_references(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[ExecutionCondition],
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    let inputs = Inputs { has_references: true, ..Inputs::new(inputs) };

    decode_part(values, term, inputs, &mut HashMap::new())
}

/// Restores a condition over the values in a body, where a reference stands for what it leads to.
pub(crate) fn decode(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[ExecutionCondition],
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    decode_part(values, term, Inputs::new(inputs), &mut HashMap::new())
}

/// Restores the condition of a completed call. What it says about the start of the call speaks of `entry`.
pub(crate) fn decode_completion(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[ExecutionCondition],
    entry: &[ExecutionCondition],
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    let inputs = Inputs { entry: Some(entry), ..Inputs::new(inputs) };

    decode_part(values, term, inputs, &mut HashMap::new())
}

/// Restores a condition for a proof from trusted evidence. Each argument of a trusted predicate that says whose value it
/// is takes the input from `owners`.
pub(crate) fn decode_trusted(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: &[ExecutionCondition],
    entry: Option<&[ExecutionCondition]>,
    owners: OwnerInputs<'_>,
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    let inputs = Inputs { entry, owners: Some(owners), ..Inputs::new(inputs) };

    decode_part(values, term, inputs, &mut HashMap::new())
}

/// Restores what the body of a `const` function establishes for the numbered call to it. `inputs` ends with the result.
pub(crate) fn decode_body_facts<'a>(
    values: &'a SemanticValueStore,
    terms: &'a [ConstantTermId],
    inputs: &'a [ExecutionCondition],
    entry: &'a [ExecutionCondition],
    call: u32,
) -> impl Iterator<Item = Result<ExecutionCondition, SemanticValueStoreError>> {
    let inputs = Inputs {
        entry: Some(entry),
        call: Some(call),
        ..Inputs::new(inputs)
    };

    let mut parts = HashMap::new();

    terms.iter().map(move |term| decode_part(values, *term, inputs, &mut parts))
}

/// What the inputs of a condition stand for.
#[derive(Clone, Copy)]
struct Inputs<'a> {
    current: &'a [ExecutionCondition],
    /// What they held when the call started, when that is known apart.
    entry: Option<&'a [ExecutionCondition]>,
    /// The call that the condition comes from, when the body of its callee establishes the condition.
    call: Option<u32>,
    /// Whether a reference is apart from what it leads to.
    has_references: bool,
    /// Whose values the inputs are, where trusted conditions say that.
    owners: Option<OwnerInputs<'a>>,
}

/// The inputs of a condition as values with one owner, where its trusted predicates speak of owners.
#[derive(Clone, Copy)]
pub(crate) struct OwnerInputs<'a> {
    pub(crate) current: &'a [ExecutionCondition],
    /// What they were when the call started, when that is known apart.
    pub(crate) entry: Option<&'a [ExecutionCondition]>,
    /// Whether each argument of a trusted predicate says whose value it is, and not only what it contains.
    pub(crate) owned_arguments: &'a BTreeMap<PredicateInstanceData, Box<[bool]>>,
    /// Gets the owners of each other argument of the trusted predicates.
    pub(crate) others: &'a RefCell<Vec<ExecutionCondition>>,
}

impl OwnerInputs<'_> {
    /// Restores the arguments of a trusted predicate.
    fn decode_arguments(
        self,
        values: &SemanticValueStore,
        predicate: PredicateInstanceData,
        arguments: &[ConstantTermId],
        inputs: Inputs<'_>,
        parts: &mut HashMap<ConstantTermId, ExecutionCondition>,
    ) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        let owned = self
            .owned_arguments
            .get(&predicate)
            .unwrap_or_else(|| panic!("the proofs of a body know the trusted predicate {predicate:?}"));

        let owners = Inputs {
            current: self.current,
            entry: self.entry,
            owners: None,
            ..inputs
        };

        let mut owner_parts = HashMap::new();

        arguments
            .iter()
            .zip(owned)
            .map(|(argument, is_owned)| {
                let owner = decode_part(values, *argument, owners, &mut owner_parts)?;

                if *is_owned {
                    return Ok(owner.as_owner());
                }

                self.others.borrow_mut().push(owner);

                decode_part(values, *argument, inputs, parts)
            })
            .collect()
    }
}

impl ExecutionCondition {
    /// Returns the condition with the values of a body as values with an owner.
    pub(crate) fn as_owner(&self) -> Self {
        match self.kind() {
            K::BodyValue(name, ty) => Self::new(K::BodyOwner(*name, *ty)),
            _ => self.map_children(Self::as_owner),
        }
    }

    /// Whether the condition says whose value something is.
    pub(crate) fn names_owner(&self) -> bool {
        matches!(self.kind(), K::BodyOwner(..)) || self.children().any(Self::names_owner)
    }

    /// Returns the condition with the owners in it as plain values of the body.
    pub(crate) fn without_owners(&self) -> Self {
        match self.kind() {
            K::BodyOwner(name, ty) => Self::new(K::BodyValue(*name, *ty)),
            _ => self.map_children(Self::without_owners),
        }
    }
}

impl<'a> Inputs<'a> {
    const fn new(current: &'a [ExecutionCondition]) -> Self {
        Self {
            current,
            entry: None,
            call: None,
            has_references: false,
            owners: None,
        }
    }
}

/// Decodes each part once, even when the term uses it many times.
fn decode_part(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: Inputs<'_>,
    parts: &mut HashMap<ConstantTermId, ExecutionCondition>,
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    if let Some(condition) = parts.get(&term) {
        return Ok(condition.clone());
    }

    let condition = decode_term(values, term, inputs, parts)?;

    parts.insert(term, condition.clone());

    Ok(condition)
}

fn decode_term(
    values: &SemanticValueStore,
    term: ConstantTermId,
    inputs: Inputs<'_>,
    parts: &mut HashMap<ConstantTermId, ExecutionCondition>,
) -> Result<ExecutionCondition, SemanticValueStoreError> {
    Ok(match values.constant_term_data(term) {
        ConstantTermData::Typed { term, ty } => {
            let condition = decode_part(values, *term, inputs, parts)?;

            if let K::Call(callable, implementation, witnesses, operands, _) = condition.kind() {
                ExecutionCondition::new(K::Call(
                    *callable,
                    *implementation,
                    std::sync::Arc::clone(witnesses),
                    operands.clone(),
                    Some(super::ExecutionCallResult::new(values, *ty)),
                ))
            } else {
                condition
            }
        }
        ConstantTermData::Parameter(_)
        | ConstantTermData::DefinitionApplication { .. }
        | ConstantTermData::TraitConstant { .. } => {
            ExecutionCondition::new(K::Input(super::ValueName::constant(values, term)))
        }
        ConstantTermData::Value(value) => {
            let value = values.shared_constant_value_data(*value);

            match value.kind() {
                ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
                ConstantValueKind::Error => ExecutionCondition::unknown(),
                _ => ExecutionCondition::new(crate::ExecutionConditionKind::Literal(value)),
            }
        }
        ConstantTermData::VariantTest { subject, variant } => {
            decode_part(values, *subject, inputs, parts)?.matches_variant(*variant)
        }
        ConstantTermData::NullablePresent(value) => ExecutionCondition::new(crate::ExecutionConditionKind::Present(
            std::sync::Arc::new(decode_part(values, *value, inputs, parts)?),
        )),
        ConstantTermData::CallableArgument(ordinal) => {
            let index = usize::try_from(ordinal.raw()).ok();

            match index {
                Some(index) if index == inputs.current.len() => ExecutionCondition::result(),
                Some(index) => inputs.current.get(index).cloned().unwrap_or_else(ExecutionCondition::unknown),
                None => ExecutionCondition::unknown(),
            }
        }
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::PredicateTrust,
            operand,
        } if let Some(owners) = inputs.owners
            && let ConstantTermData::PredicateCall { predicate, arguments } = values.constant_term_data(*operand) =>
        {
            let arguments = owners.decode_arguments(values, *predicate, arguments, inputs, parts)?;

            let claimed = ExecutionCondition::predicate(predicate.definition(), predicate.substitution(), arguments);

            ExecutionCondition::new(K::Trusted(std::sync::Arc::new(claimed)))
        }
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::PredicateTrust,
            operand,
        } => ExecutionCondition::new(crate::ExecutionConditionKind::Trusted(std::sync::Arc::new(decode_part(
            values, *operand, inputs, parts,
        )?))),
        ConstantTermData::Unary {
            operation:
                bray_symbols::ConstantUnaryOperation::BorrowObservation
                | bray_symbols::ConstantUnaryOperation::ValueDescriptorObservation,
            operand,
        } if !inputs.has_references => decode_part(values, *operand, inputs, parts)?,
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::BorrowObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?.borrowed(),
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::DescriptorObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?
            .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::ValueDescriptorObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?.descriptor(super::ExecutionDescriptorKind::Value),
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::EntryCondition,
            operand,
        } if let Some(entry) = inputs.entry => {
            let owners = inputs.owners.map(|owners| OwnerInputs {
                current: owners
                    .entry
                    .expect("the owners of the inputs are known wherever their contents are"),
                ..owners
            });

            let inputs = Inputs { current: entry, owners, ..inputs };

            decode_part(values, *operand, inputs, &mut HashMap::new())?
        }
        ConstantTermData::Unary {
            operation: bray_symbols::ConstantUnaryOperation::EntryCondition,
            operand,
        } => ExecutionCondition::new(crate::ExecutionConditionKind::Entry {
            condition: std::sync::Arc::new(decode_part(values, *operand, inputs, parts)?),
            captured: false,
        }),
        ConstantTermData::Unary { operation, operand } => ExecutionCondition::operation(
            unary_operator(*operation),
            vec![decode_part(values, *operand, inputs, parts)?],
        ),
        ConstantTermData::Binary {
            operation: ConstantBinaryOperation::Same,
            left,
            right,
        } => ExecutionCondition::value_alias(
            decode_part(values, *left, inputs, parts)?,
            decode_part(values, *right, inputs, parts)?,
        ),
        ConstantTermData::Unnamed { ordinal, ty } => inputs.call.map_or_else(ExecutionCondition::unknown, |call| {
            ExecutionCondition::new(K::BodyValue(
                crate::body::BodyValueName::Inside { call, value: ordinal.raw() },
                *ty,
            ))
        }),
        ConstantTermData::Binary { operation, left, right } => ExecutionCondition::operation(
            binary_operator(*operation),
            vec![
                decode_part(values, *left, inputs, parts)?,
                decode_part(values, *right, inputs, parts)?,
            ],
        ),
        ConstantTermData::Call {
            callable,
            arguments,
            implementation,
            implementation_witnesses,
        } => ExecutionCondition::call(
            *values.callable_instance_data(*callable),
            *implementation,
            implementation_witnesses.iter().copied(),
            arguments
                .iter()
                .map(|argument| decode_part(values, *argument, inputs, parts))
                .collect::<Result<_, _>>()?,
            None,
        ),
        ConstantTermData::PredicateCall { predicate, arguments } => ExecutionCondition::predicate(
            predicate.definition(),
            predicate.substitution(),
            arguments
                .iter()
                .map(|argument| decode_part(values, *argument, inputs, parts))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        ConstantTermData::Projection(projection) => {
            let subject = decode_part(values, projection.subject(), inputs, parts)?;

            crate::storage::constant_storage_projection(projection.kind())
                .map_or_else(ExecutionCondition::unknown, |projection| subject.project(projection))
        }
        _ => ExecutionCondition::unknown(),
    })
}

#[cfg(test)]
mod tests {
    use super::{execution_condition_from_term, execution_condition_term};
    use crate::execution_guarantees::ExecutionCondition;
    use crate::test_support::{TestCheckerContext, callable_instance, empty_substitution, semantic_values};
    use bray_bound_tree::BoundReferenceTarget;
    use bray_symbols::{
        CallImplementation, CallableParameterSymbolId, FunctionSymbolId, ImplementationInstanceData,
        ImplementationSymbolId, SymbolId, UnnamedTraitImplementationSymbolId,
    };

    #[test]
    fn portable_descriptor_calls_keep_their_observation_after_substitution() {
        let values = semantic_values();
        let context = TestCheckerContext::new(false);

        let boolean_type = crate::representation::representation_type_for_context(
            &context,
            bray_compiler_known::RepresentationRole::ScalarBool,
        );

        let parameter =
            BoundReferenceTarget::Surface(CallableParameterSymbolId::from_symbol_id(SymbolId::new(904)).into());

        let callable = callable_instance(FunctionSymbolId::from_symbol_id(SymbolId::new(905)).into());

        let condition = ExecutionCondition::call(
            callable,
            None,
            [],
            vec![
                ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()))
                    .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference),
            ],
            None,
        );

        let term = execution_condition_term(values, &condition, &[parameter], boolean_type)
            .expect("descriptor call encodes")
            .expect("descriptor call is portable");

        let decoded = execution_condition_from_term(values, term, &[parameter]).expect("descriptor call decodes");

        assert_eq!(decoded, condition);

        let owner = ExecutionCondition::new(crate::ExecutionConditionKind::Input(crate::ValueName::argument(
            bray_symbols::SymbolOrdinal::new(0),
        )));

        let actual = ExecutionCondition::reference_value(owner.clone().borrowed(), ExecutionCondition::unknown());

        let substituted = decoded.substitute(&|_| actual.clone(), &ExecutionCondition::unknown());

        assert_eq!(
            substituted,
            ExecutionCondition::call(
                callable,
                None,
                [],
                vec![owner.descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Reference)],
                None
            )
        );

        let raw = ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()))
            .descriptor(crate::execution_guarantees::ExecutionDescriptorKind::Value);

        let term = execution_condition_term(values, &raw, &[parameter], boolean_type)
            .expect("raw descriptor encodes")
            .expect("raw descriptor is portable");

        let decoded = execution_condition_from_term(values, term, &[parameter]).expect("raw descriptor decodes");

        assert_eq!(decoded, raw);

        assert_eq!(
            decoded.substitute(&|_| actual.clone(), &ExecutionCondition::unknown(),),
            ExecutionCondition::unknown(),
            "a known view descriptor cannot invent the unknown raw pointer stored through it"
        );
    }

    #[test]
    fn portable_calls_preserve_witness_choices_and_argument_substitution() {
        let values = semantic_values();
        let context = TestCheckerContext::new(false);

        let boolean_type = crate::representation::representation_type_for_context(
            &context,
            bray_compiler_known::RepresentationRole::ScalarBool,
        );

        let callable = callable_instance(FunctionSymbolId::from_symbol_id(SymbolId::new(900)).into());

        let witnesses = [901, 902].map(|ordinal| {
            let definition = ImplementationSymbolId::UnnamedTrait(UnnamedTraitImplementationSymbolId::from_symbol_id(
                SymbolId::new(ordinal),
            ));

            values
                .intern_implementation_instance(ImplementationInstanceData::new(
                    definition,
                    empty_substitution(definition.into_any()),
                ))
                .expect("checked implementation belongs to this semantic store")
        });

        let selected = Some(CallImplementation::Selected(witnesses[0]));

        let parameter =
            BoundReferenceTarget::Surface(CallableParameterSymbolId::from_symbol_id(SymbolId::new(903)).into());

        let argument = ExecutionCondition::new(crate::ExecutionConditionKind::Input(parameter.into()));

        let condition = ExecutionCondition::call(callable, selected, [witnesses[1]], vec![argument.clone()], None);

        let other = ExecutionCondition::call(callable, selected, [witnesses[0]], vec![argument], None);

        assert_ne!(condition, other);

        let term = execution_condition_term(values, &condition, &[parameter], boolean_type)
            .expect("portable call encodes")
            .expect("checked call is portable");

        let decoded = execution_condition_from_term(values, term, &[parameter]).expect("portable call decodes");

        assert_eq!(decoded, condition);

        let substituted = decoded.substitute(&|_| ExecutionCondition::boolean(true), &ExecutionCondition::unknown());

        let expected = ExecutionCondition::call(
            callable,
            selected,
            [witnesses[1]],
            vec![ExecutionCondition::boolean(true)],
            None,
        );

        assert_eq!(substituted, expected);

        let reference_type = values
            .intern_type(bray_symbols::TypeData::Borrow {
                kind: bray_symbols::BorrowKind::Shared,
                target: boolean_type,
            })
            .expect("checked borrowed result type");

        let borrowed = ExecutionCondition::call(
            callable,
            selected,
            [witnesses[1]],
            vec![ExecutionCondition::new(
                crate::ExecutionConditionKind::Input(parameter.into()),
            )],
            Some(crate::execution_guarantees::ExecutionCallResult::new(values, reference_type)),
        )
        .borrowed();

        let term = execution_condition_term(values, &borrowed, &[parameter], boolean_type)
            .expect("typed reference computation encodes")
            .expect("typed reference computation is portable");

        assert_eq!(
            execution_condition_from_term(values, term, &[parameter]).expect("typed reference computation decodes"),
            borrowed
        );

        assert_eq!(borrowed.ownership_identity(), None);
    }
}
