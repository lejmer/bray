use std::sync::Arc;

use bray_base::sorted_unique_shared_slice;
use bray_symbols_derive::SemanticValue;

use crate::{AccessPath, ExecutionProperty, SemanticIds, SymbolIds};

/// What holds after every call to a `const` function, because its body or its declaration says so. A default value is a
/// call whose inputs are the arguments before it, and a static holds the result of a call without inputs.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallFacts<I: SemanticIds = SymbolIds> {
    conditions: Arc<[I::ConstantTerm]>,
    evidence: Arc<[I::ConstantTerm]>,
    inputs: u32,
    changes_inputs: bool,
    is_constant: bool,
    needs_capacity: bool,
    #[semantic(set)]
    properties: Arc<[ExecutionProperty]>,
    lent: Option<Arc<[u32]>>,
    handed_on: Option<Arc<[u32]>>,
    outside: Arc<[AccessPath<I>]>,
}

impl<I: SemanticIds> CallFacts<I> {
    /// Creates facts over a number of inputs. `changes_inputs` says whether the conditions also speak of the inputs after
    /// the call.
    pub fn new(conditions: impl IntoIterator<Item = I::ConstantTerm>, inputs: usize, changes_inputs: bool) -> Self {
        Self {
            conditions: conditions.into_iter().collect(),
            evidence: Arc::default(),
            inputs: u32::try_from(inputs).expect("the inputs of a callable fit in u32"),
            changes_inputs,
            is_constant: false,
            needs_capacity: false,
            properties: Arc::default(),
            lent: None,
            handed_on: None,
            outside: Arc::default(),
        }
    }

    /// Adds the execution properties that the body keeps, apart from the cleanup capacity that it may need.
    pub fn with_properties(self, properties: impl IntoIterator<Item = ExecutionProperty>) -> Self {
        Self {
            properties: sorted_unique_shared_slice(properties),
            ..self
        }
    }

    /// Records the inputs that the result of a default value can borrow from: those whose own storage it borrows, and
    /// those whose borrows it holds.
    pub fn with_borrowed_inputs(self, lent: impl Into<Arc<[u32]>>, handed_on: impl Into<Arc<[u32]>>) -> Self {
        Self {
            lent: Some(lent.into()),
            handed_on: Some(handed_on.into()),
            ..self
        }
    }

    /// Records the storage that no input leads to and that code can change through the result of a default value, as the
    /// entries of a `borrows(...)` clause that name it: parts of statics, and `external`.
    pub fn with_outside_borrows(self, outside: impl Into<Arc<[AccessPath<I>]>>) -> Self {
        Self { outside: outside.into(), ..self }
    }

    /// Records whether the compiler can evaluate the body.
    pub fn with_constness(self, is_constant: bool) -> Self {
        Self { is_constant, ..self }
    }

    /// Records whether the body may create an owner that needs cleanup capacity.
    pub fn with_capacity_need(self, needs_capacity: bool) -> Self {
        Self { needs_capacity, ..self }
    }

    /// Adds trusted conditions about the result. They hold only for a value that the body has really given.
    pub fn with_evidence(self, evidence: impl IntoIterator<Item = I::ConstantTerm>) -> Self {
        Self { evidence: evidence.into_iter().collect(), ..self }
    }

    /// Returns the conditions over the inputs, from a receiver on, and the result, which comes last.
    pub fn conditions(&self) -> &[I::ConstantTerm] {
        &self.conditions
    }

    /// Returns the trusted conditions about the result, over the same inputs. A function states those of its result in
    /// its contract, so only a static and a default value have any here.
    pub fn evidence(&self) -> &[I::ConstantTerm] {
        &self.evidence
    }

    /// Returns the number of inputs, with a receiver.
    pub const fn inputs(&self) -> u32 {
        self.inputs
    }

    /// Whether a call can change what its arguments lead to, so the conditions also speak of the inputs after it.
    pub const fn changes_inputs(&self) -> bool {
        self.changes_inputs
    }

    /// Whether the compiler can evaluate the body. A function declares that it is `const`, so this speaks of a default
    /// value only.
    pub const fn is_constant(&self) -> bool {
        self.is_constant
    }

    /// Whether the body keeps an execution property. A function declares what it promises, so only a default value keeps
    /// any here.
    pub fn keeps(&self, property: ExecutionProperty) -> bool {
        !self.needs_capacity && self.keeps_apart_from_capacity(property)
    }

    /// Whether the body keeps an execution property as long as cleanup capacity is there for the owners that it creates.
    pub fn keeps_apart_from_capacity(&self, property: ExecutionProperty) -> bool {
        self.properties.iter().any(|kept| kept.implies(property))
    }

    /// Whether the body may create an owner that needs cleanup capacity. The result type of a function tells that, so this
    /// speaks of a default value only.
    pub const fn needs_capacity(&self) -> bool {
        self.needs_capacity
    }

    /// Returns the inputs whose own storage the result of a default value can borrow, or nothing when it can be any.
    pub fn lent_inputs(&self) -> Option<&[u32]> {
        self.lent.as_deref()
    }

    /// Returns the inputs whose borrows the result of a default value can hold, or nothing when it can be any.
    pub fn handed_on_inputs(&self) -> Option<&[u32]> {
        self.handed_on.as_deref()
    }

    /// Returns the storage that no input leads to and that code can change through the result of a default value.
    pub fn outside_borrows(&self) -> &[AccessPath<I>] {
        &self.outside
    }

    /// Whether the result of a default value can borrow the storage of the input at a position.
    pub fn lends(&self, position: u32) -> bool {
        self.lent.as_ref().is_none_or(|lent| lent.contains(&position))
    }

    /// Whether the result of a default value can hold a borrow that the input at a position holds.
    pub fn hands_on(&self, position: u32) -> bool {
        self.handed_on.as_ref().is_none_or(|handed_on| handed_on.contains(&position))
    }

    /// Returns the facts with other conditions, such as those for the arguments of generic parameters.
    pub fn map_conditions<E>(
        self,
        mut map: impl FnMut(I::ConstantTerm) -> Result<I::ConstantTerm, E>,
    ) -> Result<Self, E> {
        let conditions = self.conditions.iter().copied().map(&mut map).collect::<Result<_, _>>()?;
        let evidence = self.evidence.iter().copied().map(map).collect::<Result<_, _>>()?;

        Ok(Self { conditions, evidence, ..self })
    }
}
