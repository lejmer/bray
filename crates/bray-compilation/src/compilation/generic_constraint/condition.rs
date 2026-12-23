//! Decides the static conditions under which a contract promises more.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use bray_bound_tree::BoundUnitKey;
use bray_checker::TypeNormalizer;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    CheckedConstraint, CheckedConstraintKind, GenericSubstitutionId, ProofOutcome, SymbolOrdinal, TypeId,
};

use crate::compilation::Compilation;
use crate::compilation::binder::{binding_query_error, implied_constraints};
use crate::fact::{CancellationToken, FactQueryError};

/// What code knows about its own generic parameters: from the declarations around a unit, and from the static guards of a
/// `when(...)` group. It is only worked out when a condition depends on it.
#[derive(Default)]
pub(in crate::compilation) struct KnownConditions {
    unit: Option<BoundUnitKey>,
    guards: Vec<CheckedConstraintKind>,
    found: OnceLock<FoundConditions>,
}

struct FoundConditions {
    /// The conditions, with what follows from the traits that they name.
    constraints: Vec<CheckedConstraint>,
    /// The same, with the types that they make equal replaced by the same one.
    normalized: BTreeSet<CheckedConstraintKind>,
}

impl KnownConditions {
    /// Returns what a unit knows from its place.
    pub(in crate::compilation) fn of_unit(key: &BoundUnitKey) -> Self {
        // The key shares its identity with the unit.
        Self { unit: Some(key.clone()), ..Self::default() }
    }

    /// Adds what some static guards require.
    #[must_use]
    pub(in crate::compilation) fn with_guards(
        mut self,
        guards: impl IntoIterator<Item = CheckedConstraintKind>,
    ) -> Self {
        self.guards.extend(guards);
        self.found = OnceLock::new();

        self
    }

    /// Returns what the static guards require, as they state it.
    pub(in crate::compilation) fn guards(&self) -> &[CheckedConstraintKind] {
        &self.guards
    }

    /// Returns every condition that is known, with what follows from the traits that they name.
    pub(in crate::compilation) fn constraints(
        &self,
        compilation: &Compilation,
        cancellation: &CancellationToken,
    ) -> Result<&[CheckedConstraint], FactQueryError> {
        Ok(&self.found(compilation, cancellation)?.constraints)
    }

    fn found(
        &self,
        compilation: &Compilation,
        cancellation: &CancellationToken,
    ) -> Result<&FoundConditions, FactQueryError> {
        if let Some(found) = self.found.get() {
            return Ok(found);
        }

        let found = compilation.found_conditions(self, cancellation)?;

        Ok(self.found.get_or_init(|| found))
    }
}

impl Compilation {
    fn found_conditions(
        &self,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<FoundConditions, FactQueryError> {
        let mut conditions = known.guards.iter().copied().collect::<BTreeSet<_>>();

        // What is wrong with the declarations around a unit is reported where they are written.
        if let Some(key) = &known.unit {
            let bound = self.bound_unit_with_cancellation(key.clone(), cancellation)?;
            let unit = bray_checker::semantic_unit_context(self.symbol_graph()?, bound.result().value());
            let checker = self.checker_context_for(key, cancellation)?;

            conditions.extend(bray_checker::active_constraint_evidence(
                &checker,
                &unit,
                &mut DiagnosticBag::new(),
            )?);
        }

        let mut constraints = conditions
            .into_iter()
            .zip(0..)
            .map(|(condition, ordinal)| CheckedConstraint::from_kind(SymbolOrdinal::new(ordinal), condition))
            .collect::<Vec<_>>();

        let context = self.binding_context(cancellation)?;
        let implied = implied_constraints(&context, &constraints, constraints.len()).map_err(binding_query_error)?;

        constraints.extend(implied);

        let checker = self.checker_context(cancellation)?.with_type_constraints(&constraints);
        let mut normalizer = TypeNormalizer::new(&checker, None);

        let normalized = constraints
            .iter()
            .map(|constraint| Ok(normalizer.normalize_constraint_types(constraint.kind())?))
            .collect::<Result<_, FactQueryError>>()?;

        Ok(FoundConditions { constraints, normalized })
    }

    /// Returns a condition that a declaration states about its generic parameters, written for the arguments in
    /// `substitution`.
    pub(in crate::compilation) fn applied_condition(
        &self,
        condition: CheckedConstraintKind,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<CheckedConstraintKind, FactQueryError> {
        let condition = self
            .semantic_value_store()?
            .substitute_value(&condition, substitution)
            .map_err(FactQueryError::SemanticValueStore)?;

        // `Self` in a generic implementation depends on the arguments too.
        let checker = self.checker_context(cancellation)?;

        TypeNormalizer::new(&checker, Some(substitution))
            .normalize_constraint_types(condition)
            .map_err(FactQueryError::from)
    }

    /// Whether a condition that a declaration states about its generic parameters holds for the arguments in
    /// `substitution`, which can name generic parameters that `known` is about.
    pub(in crate::compilation) fn static_condition_holds(
        &self,
        condition: CheckedConstraintKind,
        substitution: GenericSubstitutionId,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let condition = self.applied_condition(condition, substitution, cancellation)?;

        Ok(self.static_condition_outcome(condition, known, cancellation)? == ProofOutcome::Proven)
    }

    /// Decides a static condition where some others are known. The answer is unknown while it depends on generic
    /// parameters that they don't say enough about.
    pub(in crate::compilation) fn static_condition_outcome(
        &self,
        condition: CheckedConstraintKind,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<ProofOutcome, FactQueryError> {
        let outcome = self.closed_condition_outcome(condition, cancellation)?;

        if outcome != ProofOutcome::Unknown {
            return Ok(outcome);
        }

        let found = known.found(self, cancellation)?;

        if found.normalized.is_empty() {
            return Ok(outcome);
        }

        let checker = self.checker_context(cancellation)?.with_type_constraints(&found.constraints);

        // What is wrong with a condition is reported where it is written.
        let follows =
            bray_checker::constraint_follows(&checker, condition, &found.normalized, &mut DiagnosticBag::new())?
                || self.predicate_is_implied(condition, &found.normalized)?;

        Ok(if follows {
            ProofOutcome::Proven
        } else {
            outcome
        })
    }

    /// Returns the type that a type is where some conditions are known, as `T == u32` makes `T` the type `u32`.
    pub(in crate::compilation) fn known_type(
        &self,
        ty: TypeId,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, FactQueryError> {
        let constraints = known.constraints(self, cancellation)?;

        if constraints
            .iter()
            .all(|constraint| constraint.type_equality_requirement().is_none())
        {
            return Ok(ty);
        }

        let checker = self.checker_context(cancellation)?.with_type_constraints(constraints);

        TypeNormalizer::new(&checker, None)
            .normalize_type(ty)
            .map_err(FactQueryError::from)
    }

    /// Whether the known conditions show that values of an open type are copied, so that they need no cleanup.
    pub(in crate::compilation) fn is_known_copyable(
        &self,
        ty: TypeId,
        known: &KnownConditions,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        for constraint in &known.found(self, cancellation)?.normalized {
            if let CheckedConstraintKind::TraitSatisfaction { subject, application } = *constraint
                && subject == ty
                && self.is_copyable_trait(values.trait_application_data(application).definition())?
            {
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// Whether the known predicates about constants establish another one, as `N > 5` establishes `N > 3`.
    fn predicate_is_implied(
        &self,
        condition: CheckedConstraintKind,
        known: &BTreeSet<CheckedConstraintKind>,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;

        let stated = |constraint: CheckedConstraintKind| {
            let CheckedConstraintKind::Predicate(predicate) = constraint else {
                return Ok(None);
            };

            // A static condition reads no input of a call.
            predicate
                .condition()
                .map(|condition| bray_checker::execution_condition_from_type_term(values, condition, 0))
                .transpose()
                .map_err(FactQueryError::SemanticValueStore)
        };

        let Some(condition) = stated(condition)? else {
            return Ok(false);
        };

        let known = known
            .iter()
            .filter_map(|constraint| stated(*constraint).transpose())
            .collect::<Result<Vec<_>, FactQueryError>>()?;

        Ok(bray_checker::execution_condition_follows(&condition, &known))
    }

    /// Decides a static condition from the types and the values in it alone.
    fn closed_condition_outcome(
        &self,
        condition: CheckedConstraintKind,
        cancellation: &CancellationToken,
    ) -> Result<ProofOutcome, FactQueryError> {
        match condition {
            CheckedConstraintKind::TraitSatisfaction { subject, application } => {
                self.trait_condition_outcome(subject, application, cancellation)
            }
            CheckedConstraintKind::Condition { condition, subject } => Ok(*self
                .condition_outcome(condition, subject, DiagnosticBag::new(), cancellation)?
                .value()),
            CheckedConstraintKind::TypeEquality { left, right } => {
                self.type_equality_outcome(left, right, cancellation)
            }
            CheckedConstraintKind::Predicate(predicate) => match predicate.condition() {
                Some(condition) => self.closed_predicate_outcome(condition, cancellation),
                None => Ok(ProofOutcome::Unknown),
            },
        }
    }

    fn type_equality_outcome(
        &self,
        left: bray_symbols::TypeId,
        right: bray_symbols::TypeId,
        cancellation: &CancellationToken,
    ) -> Result<ProofOutcome, FactQueryError> {
        let values = self.semantic_value_store()?;
        let left = *self.normalize_constraint_type(left, cancellation)?.value();
        let right = *self.normalize_constraint_type(right, cancellation)?.value();

        Ok(if left == right {
            ProofOutcome::Proven
        } else if values.type_is_concrete(left) && values.type_is_concrete(right) {
            ProofOutcome::Disproven
        } else {
            ProofOutcome::Unknown
        })
    }
}
