use std::borrow::Cow;
use std::collections::BTreeMap;

use bray_ir::{MirBlockId, MirTerminatorKind};
use bray_symbols::SemanticValueStoreError;

use super::find::{BodyPremises, KnownFacts};
use super::merges::KeptFacts;
use crate::ExecutionCondition;
use crate::flow::dataflow::BodyLocation;

impl BodyPremises<'_> {
    /// Decides the asserted checks of the body, from what is known about the body when something else needed that
    /// already. A check that those facts don't decide may follow from what a loop keeps.
    pub(in crate::flow) fn decided_checks(
        &self,
        known: Option<&KnownFacts>,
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

        if open.is_empty() {
            return Ok(decided);
        }

        let known = match known {
            Some(known) => Cow::Borrowed(known),
            // Only the facts of the blocks that lead to a check matter to it.
            None => Cow::Owned(self.find_keeping(&self.leading_to_checks(&open), &KeptFacts::new(), None)?),
        };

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

        let goals = remaining(&mut open, &known);

        if !goals.is_empty() && self.facts.order().iter().any(|block| self.starts_loop(*block)) {
            let blocks = self.leading_to_checks(&open);

            let known =
                self.find_with_merges(&blocks, known.into_owned(), &goals, |known| Ok(remaining(&mut open, known)))?;

            remaining(&mut open, &known);
        }

        Ok(decided)
    }

    fn leading_to_checks(&self, open: &[(MirBlockId, ExecutionCondition)]) -> Vec<MirBlockId> {
        self.facts.leading_to(open.iter().map(|(check, _)| *check))
    }

    fn checked_condition(&self, check: MirBlockId) -> ExecutionCondition {
        let MirTerminatorKind::Branch { condition, .. } = self.block(check).terminator().kind() else {
            panic!("the asserted check of {check:?} is a branch");
        };

        self.terms.operand_at(BodyLocation::Terminator(check), condition)
    }
}
