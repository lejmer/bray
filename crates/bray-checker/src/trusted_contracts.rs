/// Predicate meaning needed while normalizing execution conditions.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PredicateConditionInput {
    condition: Option<bray_symbols::ConstantTermId>,
    domain: bray_symbols::PredicateDomain,
}

impl PredicateConditionInput {
    /// Creates one predicate input from its retained meaning and checking authority.
    pub const fn new(condition: Option<bray_symbols::ConstantTermId>, domain: bray_symbols::PredicateDomain) -> Self {
        Self { condition, domain }
    }

    /// Returns the predicate body term when the declaration defines one.
    pub const fn condition(self) -> Option<bray_symbols::ConstantTermId> {
        self.condition
    }

    /// Returns the authority required to establish the predicate.
    pub const fn domain(self) -> bray_symbols::PredicateDomain {
        self.domain
    }
}
