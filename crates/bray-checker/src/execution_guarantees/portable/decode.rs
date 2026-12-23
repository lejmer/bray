use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::num::NonZeroU16;
use std::sync::Arc;

use bray_bound_tree::BoundReferenceTarget;
use bray_symbols::{
    ConstantBinaryOperation, ConstantProjectionKind, ConstantTermData, ConstantTermId, ConstantUnaryOperation,
    ConstantValueData, ConstantValueKind, PredicateInstanceData, SemanticValueStore, SemanticValueStoreError,
    SymbolOrdinal, TargetSizedIntegerType, TypeData,
};

use crate::constant::operator::{binary_operator, unary_operator};
use crate::execution_guarantees::{
    ConditionPosition, ExecutionCallResult, ExecutionCallee, ExecutionCondition, ExecutionConditionKind as K,
    ExecutionDescriptorKind, ValueName,
};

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
        .map(|input| ExecutionCondition::new(K::Input(ValueName::from(input))))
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
            ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(
                u32::try_from(index).expect("checked callable parameter count must fit ordinals"),
            ))))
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
/// Only with `owners` do the conditions say which values have one owner.
pub(crate) fn decode_body_facts<'a>(
    values: &'a SemanticValueStore,
    terms: &'a [ConstantTermId],
    inputs: &'a [ExecutionCondition],
    entry: &'a [ExecutionCondition],
    owners: Option<OwnerInputs<'a>>,
    call: u32,
) -> impl Iterator<Item = Result<ExecutionCondition, SemanticValueStoreError>> {
    let inputs = Inputs {
        entry: Some(entry),
        call: Some(call),
        owners,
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
    /// What the inputs contain, where `current` says whose values they are. An index says which element it is by what it
    /// contains.
    contents: Option<&'a Inputs<'a>>,
}

/// The inputs of a condition as values with one owner, where the condition speaks of owners.
#[derive(Clone, Copy)]
pub(crate) struct OwnerInputs<'a> {
    pub(crate) current: &'a [ExecutionCondition],
    /// What they were when the call started, when that is known apart.
    pub(crate) entry: Option<&'a [ExecutionCondition]>,
    /// How to read the trusted predicates, when the condition is for a proof from trusted evidence.
    pub(crate) trusted: Option<TrustedArguments<'a>>,
}

/// What the arguments of trusted predicates speak of.
#[derive(Clone, Copy)]
pub(crate) struct TrustedArguments<'a> {
    /// Whether each argument of a trusted predicate says whose value it is, and not only what it contains.
    pub(crate) owned_arguments: &'a BTreeMap<PredicateInstanceData, Box<[bool]>>,
    /// Gets the owners of each other argument of the trusted predicates.
    pub(crate) others: &'a RefCell<Vec<ExecutionCondition>>,
}

impl OwnerInputs<'_> {
    /// Restores a part of a condition as a value with one owner.
    fn decode(
        self,
        values: &SemanticValueStore,
        term: ConstantTermId,
        inputs: Inputs<'_>,
        parts: &mut HashMap<ConstantTermId, ExecutionCondition>,
    ) -> Result<ExecutionCondition, SemanticValueStoreError> {
        let owners = Inputs {
            current: self.current,
            entry: self.entry,
            owners: None,
            contents: Some(&inputs),
            ..inputs
        };

        decode_part(values, term, owners, parts)
    }

    /// Restores the arguments of a trusted predicate.
    fn decode_arguments(
        self,
        trusted: TrustedArguments<'_>,
        values: &SemanticValueStore,
        predicate: PredicateInstanceData,
        arguments: &[ConstantTermId],
        inputs: Inputs<'_>,
        parts: &mut HashMap<ConstantTermId, ExecutionCondition>,
    ) -> Result<Vec<ExecutionCondition>, SemanticValueStoreError> {
        let owned = trusted
            .owned_arguments
            .get(&predicate)
            .unwrap_or_else(|| panic!("the proofs of a body know the trusted predicate {predicate:?}"));

        let mut owner_parts = HashMap::new();

        arguments
            .iter()
            .zip(owned)
            .map(|(argument, is_owned)| {
                let owner = self.decode(values, *argument, inputs, &mut owner_parts)?;

                if *is_owned {
                    return Ok(owner.as_owner());
                }

                trusted.others.borrow_mut().push(owner);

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
            // An index says which element it is by what it contains.
            K::Element(sequence, index) => sequence.as_owner().element(index.as_ref().clone()),
            K::Slice { sequence, start, end } => {
                sequence.as_owner().slice(start.as_deref().cloned(), end.as_deref().cloned())
            }
            K::Updated { sequence, index, element } => {
                sequence.as_owner().updated(index.as_ref().clone(), element.as_owner())
            }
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
            contents: None,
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
                    Arc::clone(witnesses),
                    operands.clone(),
                    Some(ExecutionCallResult::new(values, *ty)),
                ))
            } else {
                condition
            }
        }
        ConstantTermData::Parameter(_)
        | ConstantTermData::DefinitionApplication { .. }
        | ConstantTermData::TraitConstant { .. }
        | ConstantTermData::Code(_) => ExecutionCondition::new(K::Input(ValueName::constant(values, term))),
        ConstantTermData::Value(value) => {
            let value = values.shared_constant_value_data(*value);

            match value.kind() {
                ConstantValueKind::Boolean(value) => ExecutionCondition::boolean(*value),
                ConstantValueKind::Error => ExecutionCondition::unknown(),
                _ => ExecutionCondition::new(K::Literal(value)),
            }
        }
        // A generic argument such as the `1` of `Container<i32, 1>` keeps its integer apart from the target's width. A
        // proof only needs its exact value.
        ConstantTermData::IntegerLiteral { ty, value } => {
            let signed = *ty == TargetSizedIntegerType::Isize;
            let width = value.magnitude_bits().max(1) + usize::from(signed);

            let bits = NonZeroU16::new(u16::try_from(width).expect("an integer literal has fewer than 65536 bits"))
                .expect("an integer has at least one bit");

            let exact = values.intern_type(TypeData::ExactInteger { bits, signed })?;

            ExecutionCondition::new(K::Literal(Arc::new(ConstantValueData::new(
                exact,
                ConstantValueKind::Integer(value.clone()),
            ))))
        }
        ConstantTermData::VariantTest { subject, variant } => {
            decode_part(values, *subject, inputs, parts)?.matches_variant(*variant)
        }
        ConstantTermData::NullablePresent(value) => {
            ExecutionCondition::new(K::Present(Arc::new(decode_part(values, *value, inputs, parts)?)))
        }
        ConstantTermData::CallableArgument(ordinal) => {
            let index = usize::try_from(ordinal.raw()).ok();

            match index {
                Some(index) if index == inputs.current.len() => ExecutionCondition::result(),
                Some(index) => inputs.current.get(index).cloned().unwrap_or_else(ExecutionCondition::unknown),
                None => ExecutionCondition::unknown(),
            }
        }
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::PredicateTrust,
            operand,
        } if let Some(owners) = inputs.owners
            && let Some(trusted) = owners.trusted
            && let ConstantTermData::PredicateCall { predicate, arguments } = values.constant_term_data(*operand) =>
        {
            let arguments = owners.decode_arguments(trusted, values, *predicate, arguments, inputs, parts)?;

            let claimed = ExecutionCondition::predicate(*predicate, arguments);

            ExecutionCondition::new(K::Trusted(Arc::new(claimed)))
        }
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::PredicateTrust,
            operand,
        } => ExecutionCondition::new(K::Trusted(Arc::new(decode_part(values, *operand, inputs, parts)?))),
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::BorrowObservation | ConstantUnaryOperation::ValueDescriptorObservation,
            operand,
        } if !inputs.has_references => decode_part(values, *operand, inputs, parts)?,
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::BorrowObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?.borrowed(),
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::OwnerObservation,
            operand,
        } => match inputs.owners {
            Some(owners) => owners.decode(values, *operand, inputs, &mut HashMap::new())?.as_owner(),
            None => decode_part(values, *operand, inputs, parts)?,
        },
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::DescriptorObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?.descriptor(ExecutionDescriptorKind::Reference),
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::ValueDescriptorObservation,
            operand,
        } => decode_part(values, *operand, inputs, parts)?.descriptor(ExecutionDescriptorKind::Value),
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::EntryCondition,
            operand,
        } if let Some(entry) = inputs.entry => {
            let owners = inputs.owners.map(|owners| OwnerInputs {
                current: owners
                    .entry
                    .expect("the owners of the inputs are known wherever their contents are"),
                ..owners
            });

            let contents = inputs.contents.map(|contents| Inputs {
                current: contents
                    .entry
                    .expect("the contents of the inputs are known wherever their owners are"),
                ..*contents
            });

            let inputs = Inputs {
                current: entry,
                owners,
                contents: contents.as_ref(),
                ..inputs
            };

            decode_part(values, *operand, inputs, &mut HashMap::new())?
        }
        ConstantTermData::Unary {
            operation: ConstantUnaryOperation::EntryCondition,
            operand,
        } => ExecutionCondition::new(K::Entry {
            condition: Arc::new(decode_part(values, *operand, inputs, parts)?),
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
                crate::flow::BodyValueName::Inside { call, value: ordinal.raw() },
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
        ConstantTermData::DefaultValue {
            provider,
            substitution,
            implementation,
            implementation_witnesses,
            arguments,
        } => ExecutionCondition::call(
            ExecutionCallee::Default(*provider, *substitution),
            *implementation,
            implementation_witnesses.iter().copied(),
            arguments
                .iter()
                .map(|argument| decode_part(values, *argument, inputs, parts))
                .collect::<Result<_, _>>()?,
            None,
        ),
        ConstantTermData::PredicateCall { predicate, arguments } => ExecutionCondition::predicate(
            *predicate,
            arguments
                .iter()
                .map(|argument| decode_part(values, *argument, inputs, parts))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        ConstantTermData::Projection(projection) => {
            let subject = decode_part(values, projection.subject(), inputs, parts)?;

            // An index says which element it is by what it contains.
            let mut decode_index = |index| match inputs.contents {
                Some(contents) => decode_part(values, index, *contents, &mut HashMap::new()),
                None => decode_part(values, index, inputs, parts),
            };

            match projection.kind() {
                ConstantProjectionKind::ArrayElement(index) => return Ok(subject.element(decode_index(index)?)),
                ConstantProjectionKind::ArraySlice { lower, upper } => {
                    let lower = lower.map(&mut decode_index).transpose()?;
                    let upper = upper.map(&mut decode_index).transpose()?;

                    return Ok(subject.slice(lower, upper));
                }
                _ => {}
            }

            crate::storage::constant_storage_projection(projection.kind())
                .map_or_else(ExecutionCondition::unknown, |projection| subject.project(projection))
        }
        ConstantTermData::Every { position, ty, start, end, condition } => ExecutionCondition::every_position(
            ConditionPosition { level: position.raw(), ty: *ty },
            decode_part(values, *start, inputs, parts)?,
            decode_part(values, *end, inputs, parts)?,
            decode_part(values, *condition, inputs, parts)?,
        ),
        ConstantTermData::Position { position, ty } => {
            ExecutionCondition::new(K::Position(ConditionPosition { level: position.raw(), ty: *ty }))
        }
        _ => ExecutionCondition::unknown(),
    })
}
