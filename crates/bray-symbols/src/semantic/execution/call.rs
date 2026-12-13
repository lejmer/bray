use std::sync::Arc;

use bray_symbols_derive::SemanticValue;

use crate::{SemanticIds, SymbolIds};

/// What holds after every call to a `const` function, because its body or its declaration says so. A default value is a
/// call whose inputs are the arguments before it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, SemanticValue)]
pub struct CallFacts<I: SemanticIds = SymbolIds> {
    conditions: Arc<[I::ConstantTerm]>,
    inputs: u32,
    changes_inputs: bool,
}

impl<I: SemanticIds> CallFacts<I> {
    /// Creates facts over a number of inputs. `changes_inputs` says whether the conditions also speak of the inputs after
    /// the call.
    pub fn new(conditions: impl IntoIterator<Item = I::ConstantTerm>, inputs: usize, changes_inputs: bool) -> Self {
        Self {
            conditions: conditions.into_iter().collect(),
            inputs: u32::try_from(inputs).expect("the inputs of a callable fit in u32"),
            changes_inputs,
        }
    }

    /// Returns the conditions over the inputs, from a receiver on, and the result, which comes last.
    pub fn conditions(&self) -> &[I::ConstantTerm] {
        &self.conditions
    }

    /// Returns the number of inputs, with a receiver.
    pub const fn inputs(&self) -> u32 {
        self.inputs
    }

    /// Whether a call can change what its arguments lead to, so the conditions also speak of the inputs after it.
    pub const fn changes_inputs(&self) -> bool {
        self.changes_inputs
    }

    /// Returns the facts with other conditions, such as those for the arguments of generic parameters.
    pub fn map_conditions<E>(self, map: impl FnMut(I::ConstantTerm) -> Result<I::ConstantTerm, E>) -> Result<Self, E> {
        let conditions = self.conditions.iter().copied().map(map).collect::<Result<_, _>>()?;

        Ok(Self { conditions, ..self })
    }
}
