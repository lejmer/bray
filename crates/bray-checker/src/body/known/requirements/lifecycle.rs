use std::cell::RefCell;

use bray_bound_tree::BoundUnitKind;
use bray_ir::MirUnitKey;
use bray_symbols::{ConstantTermId, PredicateDomain, SemanticValueStoreError, SymbolKind};

use super::super::find::BodyPremises;
use crate::ExecutionCondition;
use crate::body::known::inputs::BodyInput;
use crate::execution_guarantees::{Facts, OwnerInputs, TrustedArguments, decode_condition, decode_trusted};

impl BodyPremises<'_> {
    /// Returns the positions of the requirements of a type's own finalizer or destructor that don't follow from what the
    /// type requires of every value. Code that ends a value doesn't prove them, so a value can end wherever it exists.
    pub(in crate::body) fn unfollowed_requirements(&self) -> Result<Vec<usize>, SemanticValueStoreError> {
        let is_lifecycle = matches!(
            self.unit.key(),
            MirUnitKey::Bound(key)
                if key.kind() == BoundUnitKind::CallableBody
                    && matches!(key.declared_owner().kind(), SymbolKind::Finalizer | SymbolKind::Destructor)
        );

        if !is_lifecycle || self.clauses.requires.is_empty() {
            return Ok(Vec::new());
        }

        let current = self.inputs.iter().map(|input| input.entry.clone()).collect::<Vec<_>>();

        let read = self
            .clauses
            .requires
            .iter()
            .map(|condition| decode_condition(self.constants, *condition, &current))
            .collect::<Result<Vec<_>, _>>()?;

        // Only what types require with a trusted part can be the evidence for a trusted condition, and such evidence speaks
        // of owners.
        let has_evidence = self.requires_of_values(PredicateDomain::Trusted);

        let owned = if has_evidence && read.iter().any(ExecutionCondition::contains_trusted) {
            let owners = BodyInput::of(self.unit, &self.terms.of_owners(), &self.clauses);

            owners.into_iter().map(|input| input.entry).collect()
        } else {
            Vec::new()
        };

        let others = RefCell::new(Vec::new());

        let decode = |condition, inputs: &[ExecutionCondition], owners: &[ExecutionCondition]| {
            let owners = OwnerInputs {
                current: owners,
                entry: None,
                trusted: Some(TrustedArguments {
                    owned_arguments: &self.trusted.owned_arguments,
                    others: &others,
                }),
            };

            decode_trusted(self.constants, condition, inputs, None, owners)
        };

        let mut facts = Facts::new([]);

        for fact in self.implied_by(&current[0]).iter() {
            self.add(&mut facts, fact);
        }

        for constraint in self.clauses.constraints {
            for fact in self.held(&decode_condition(self.constants, *constraint, &[])?) {
                self.add(&mut facts, &fact);
            }
        }

        let mut unfollowed = Vec::new();

        // A requirement may rely on what the types of the values that it names require, the receiver among them.
        for (position, (condition, read)) in self.clauses.requires.iter().zip(read).enumerate() {
            for fact in self.implied_by(&read).iter() {
                self.add(&mut facts, fact);
            }

            let follows = if read.contains_trusted() {
                if !has_evidence {
                    unfollowed.push(position);

                    continue;
                }

                let owner = decode(*condition, &current, &owned)?;

                self.add_trusted_of_named(&mut facts, &owned[0], &decode)?;
                self.add_trusted_of_named(&mut facts, &owner, &decode)?;

                self.prove(&mut facts, &owner)
            } else {
                self.prove(&mut facts, &read)
            };

            if !follows {
                unfollowed.push(position);
            }
        }

        Ok(unfollowed)
    }

    /// Adds what the types of the values that a term names, or the term itself, require of them with a trusted part.
    fn add_trusted_of_named(
        &self,
        facts: &mut Facts,
        term: &ExecutionCondition,
        decode: &impl Fn(
            ConstantTermId,
            &[ExecutionCondition],
            &[ExecutionCondition],
        ) -> Result<ExecutionCondition, SemanticValueStoreError>,
    ) -> Result<(), SemanticValueStoreError> {
        let types = self.groups.types();

        let required = types
            .type_of(term)
            .and_then(|ty| self.clauses.types.get(&self.constants.unborrowed_type(ty)));

        for condition in required
            .into_iter()
            .flat_map(|requirement| requirement.trusted.iter().flatten())
        {
            let condition = decode(*condition, &[term.without_owners()], std::slice::from_ref(term))?;

            self.add(facts, &(condition, true));
        }

        for child in term.children() {
            self.add_trusted_of_named(facts, child, decode)?;
        }

        Ok(())
    }
}
