use bray_symbols::{CallableInstanceData, ImplementationRequirementKey};

use crate::SelectedImplementationWitness;

/// The declared function that an expression names as a value, instead of calling it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SelectedCallableReference {
    callable: CallableInstanceData,
    trait_dispatch: Option<ImplementationRequirementKey>,
    witness: Option<SelectedImplementationWitness>,
}

impl SelectedCallableReference {
    /// Creates a reference to a function that no trait selects.
    pub const fn new(callable: CallableInstanceData) -> Self {
        Self { callable, trait_dispatch: None, witness: None }
    }

    /// Returns the reference to a function of a trait. `trait_dispatch` is the requirement whose implementation has the
    /// function, and `witness` is the implementation where it is known.
    pub const fn with_dispatch(
        mut self,
        trait_dispatch: Option<ImplementationRequirementKey>,
        witness: Option<SelectedImplementationWitness>,
    ) -> Self {
        self.trait_dispatch = trait_dispatch;
        self.witness = witness;

        self
    }

    /// Returns the function with its generic arguments.
    pub const fn callable(self) -> CallableInstanceData {
        self.callable
    }

    /// Returns the requirement whose implementation has the function, unless `callable` already is that function.
    pub const fn trait_dispatch(self) -> Option<ImplementationRequirementKey> {
        self.trait_dispatch
    }

    /// Returns the implementation that a trait's function comes from, where it is known.
    pub const fn witness(self) -> Option<SelectedImplementationWitness> {
        self.witness
    }
}
