use std::collections::BTreeMap;

use bray_ir::{MirBlockId, MirTerminatorKind};
use bray_symbols::SemanticValueStoreError;

use super::find::{BodyPremises, KnownFacts};
use crate::ExecutionCondition;
use crate::flow::dataflow::BodyLocation;

impl BodyPremises<'_> {
    /// Decides the asserted checks of the body. A check that `known` doesn't decide may follow from what a loop keeps.
    pub(in crate::flow) fn decided_checks(
        &self,
        known: &KnownFacts,
    ) -> Result<BTreeMap<MirBlockId, bool>, SemanticValueStoreError> {
        let mut decided = BTreeMap::new();

        // Nothing holds in a block that control never reaches.
        let mut open = self
            .unit
            .asserted_checks()
            .iter()
            .filter(|check| self.facts.position(**check).is_some())
            .map(|check| (*check, self.checked_condition(*check)))
            .collect::<Vec<_>>();

        let mut remaining = |open: &mut Vec<_>, known: &KnownFacts| {
            open.retain(|(check, condition): &(MirBlockId, ExecutionCondition)| {
                let mut facts = self.at(known, BodyLocation::Terminator(*check));

                let Some(holds) = self.decide(&mut facts, condition) else {
                    return true;
                };

                decided.insert(*check, holds);

                false
            });

            open.iter()
                .map(|(_, condition)| condition.clone())
                .filter(|condition| !condition.contains_unknown())
                .collect::<Vec<_>>()
        };

        let goals = remaining(&mut open, known);

        if !goals.is_empty() && self.facts.order().iter().any(|block| self.starts_loop(*block)) {
            let blocks = self.facts.leading_to(open.iter().map(|(check, _)| *check));

            let known = self.find_with_merges(&blocks, known.clone(), &goals, |known| remaining(&mut open, known))?;

            remaining(&mut open, &known);
        }

        Ok(decided)
    }

    fn checked_condition(&self, check: MirBlockId) -> ExecutionCondition {
        let MirTerminatorKind::Branch { condition, .. } = self.block(check).terminator().kind() else {
            panic!("the asserted check of {check:?} is a branch");
        };

        self.terms.operand_at(BodyLocation::Terminator(check), condition)
    }
}
