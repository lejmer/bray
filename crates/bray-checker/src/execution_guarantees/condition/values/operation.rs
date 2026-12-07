use super::super::{ExecutionCondition, ExecutionConditionKind as K};
use bray_bound_tree::BoundOperator;
use std::sync::Arc;

impl ExecutionCondition {
    fn has_ordinary_complement(&self, terms: &std::collections::BTreeSet<Self>) -> bool {
        let K::Operation(operator, operands) = self.kind() else {
            return false;
        };

        if !matches!(operator, BoundOperator::LogicalNot | BoundOperator::NotEqual)
            || operands.contains_trusted()
            || operands.contains_unknown()
        {
            return false;
        }

        match (operator, operands.as_ref()) {
            (BoundOperator::LogicalNot, [operand]) => terms.contains(operand),
            (BoundOperator::NotEqual, [_, _]) => terms.contains(&ExecutionCondition::new(K::Operation(
                operator
                    .equality_complement()
                    .expect("inequality has an exact equality complement"),
                operands.clone(),
            ))),
            _ => false,
        }
    }

    fn boolean_operation(operator: BoundOperator, operands: Vec<Self>) -> Self {
        let conjunction = operator == BoundOperator::LogicalAnd;
        let mut pending = operands;
        let mut terms = std::collections::BTreeSet::new();

        while let Some(operand) = pending.pop() {
            match operand.kind() {
                K::Boolean(value) if *value != conjunction => return ExecutionCondition::boolean(*value),
                K::Boolean(_) => {}
                K::Operation(inner, children) if *inner == operator => pending.extend(children.iter().cloned()),
                _ => {
                    terms.insert(operand);
                }
            }
        }

        if terms.iter().any(|term| term.has_ordinary_complement(&terms)) {
            return ExecutionCondition::boolean(!conjunction);
        }

        let mut level = terms.into_iter().collect::<Vec<_>>();

        if level.is_empty() {
            return ExecutionCondition::boolean(conjunction);
        }

        // Build directly: recursively calling operation would repeatedly flatten the tree.
        // Sorted leaves and deterministic pairing give associative inputs one binary shape.
        while level.len() > 1 {
            let mut next = Vec::with_capacity(level.len().div_ceil(2));
            let mut values = level.into_iter();

            while let Some(left) = values.next() {
                next.push(match values.next() {
                    Some(right) => ExecutionCondition::new(K::Operation(operator, vec![left, right].into())),
                    None => left,
                });
            }

            level = next;
        }

        level.pop().expect("nonempty Boolean terms retain their result")
    }

    pub(crate) fn operation(operator: BoundOperator, mut operands: Vec<Self>) -> Self {
        for operand in &mut operands {
            *operand = operand.computed_value().clone();
        }

        if matches!(operator, BoundOperator::LogicalAnd | BoundOperator::LogicalOr) {
            return Self::boolean_operation(operator, operands);
        }

        if matches!(operator, BoundOperator::Equal | BoundOperator::NotEqual)
            && let [left, right] = operands.as_slice()
        {
            let nullable = match (left.kind(), right.kind()) {
                (_, K::Literal(absent)) => Some((left, absent)),
                (K::Literal(absent), _) => Some((right, absent)),
                _ => None,
            };

            if let Some((value, absent)) = nullable
                && matches!(absent.kind(), bray_symbols::ConstantValueKind::NullableAbsent)
            {
                if let Some(present) = value.known_presence() {
                    return Self::boolean(present == (operator == BoundOperator::NotEqual));
                }

                let tag = match value.kind() {
                    K::Discriminant(base) | K::Constructed(base, _) => Some(base),
                    _ => None,
                };

                if let Some(tag) = tag {
                    return Self::operation(operator, vec![(**tag).clone(), Self::new(K::Literal(Arc::clone(absent)))]);
                }
            }
        }

        if !matches!(
            operator,
            BoundOperator::LogicalNot | BoundOperator::LogicalAnd | BoundOperator::LogicalOr
        ) && operands.iter().any(Self::contains_unknown)
        {
            return Self::unknown();
        }

        if let [value] = operands.as_slice()
            && let K::Literal(value) = value.kind()
            && let Some(kind) = crate::constant::fold_numeric_sign(operator, value.kind())
        {
            return Self::new(K::Literal(Arc::new(bray_symbols::ConstantValueData::new(value.ty(), kind))));
        }

        if let [left, right] = operands.as_slice()
            && let (K::Literal(left), K::Literal(right)) = (left.kind(), right.kind())
            && matches!(
                operator,
                BoundOperator::Equal
                    | BoundOperator::NotEqual
                    | BoundOperator::Less
                    | BoundOperator::LessEqual
                    | BoundOperator::Greater
                    | BoundOperator::GreaterEqual
            )
            && let Ok(bray_symbols::ConstantValueKind::Boolean(value)) = crate::constant::fold_binary(
                // Complex numbers are only ordered by `floating_equality`.
                if matches!(left.kind(), bray_symbols::ConstantValueKind::Complex { .. })
                    && operator != BoundOperator::NotEqual
                {
                    BoundOperator::Equal
                } else {
                    operator
                },
                left.kind(),
                right.kind(),
                crate::ConstantEvaluationLimits::default().integer_bits(),
            )
        {
            return Self::boolean(value);
        }

        if let [left, right] = operands.as_slice()
            && matches!(operator, BoundOperator::Equal | BoundOperator::NotEqual)
            && (left.is_floating_literal() || right.is_floating_literal())
        {
            return Self::floating_equality(operator, operands);
        }

        if operator == BoundOperator::LogicalNot
            && let [value] = operands.as_slice()
            && let K::Operation(comparison, inner) = value.kind()
            && let Some(complement) = comparison.equality_complement()
        {
            return Self::operation(complement, inner.to_vec());
        }

        match (operator, operands.as_slice()) {
            // Strict self-ordering is false even for NaN. Equality and weak ordering
            // require value-domain evidence that this untyped normalization does not carry.
            (BoundOperator::Less | BoundOperator::Greater, [left, right]) if left == right => Self::boolean(false),
            (BoundOperator::Equal | BoundOperator::NotEqual, [left, right]) => {
                let boolean = match (left.kind(), right.kind()) {
                    (_, K::Boolean(expected)) => Some((left, *expected)),
                    (K::Boolean(expected), _) => Some((right, *expected)),
                    _ => None,
                };

                if let Some((condition, expected)) = boolean {
                    if expected == (operator == BoundOperator::Equal) {
                        return condition.clone();
                    }

                    return Self::operation(BoundOperator::LogicalNot, vec![condition.clone()]);
                }

                Self::new(K::Operation(operator, operands.into()))
            }
            (BoundOperator::LogicalNot, [value]) => match value.kind() {
                K::Boolean(value) => Self::boolean(!*value),
                K::Operation(BoundOperator::LogicalNot, inner) => inner.first().cloned().unwrap_or_else(Self::unknown),
                _ => Self::new(K::Operation(operator, operands.into())),
            },
            _ => Self::new(K::Operation(operator, operands.into())),
        }
    }

    fn is_floating_literal(&self) -> bool {
        matches!(self.kind(), K::Literal(value) if matches!(value.kind(),
            bray_symbols::ConstantValueKind::Real(_) | bray_symbols::ConstantValueKind::Complex { .. }))
    }

    /// Compares real or complex numbers. Equal ones can still differ, because `0.0 == -0.0`. So the
    /// condition only orders them, and neither number can replace the other.
    pub(crate) fn floating_equality(operator: BoundOperator, operands: Vec<Self>) -> Self {
        let equal = Self::operation(
            BoundOperator::LogicalAnd,
            vec![
                Self::operation(BoundOperator::LessEqual, operands.clone()),
                Self::operation(BoundOperator::GreaterEqual, operands),
            ],
        );

        if operator == BoundOperator::Equal {
            equal
        } else {
            Self::operation(BoundOperator::LogicalNot, vec![equal])
        }
    }

    /// The two numbers of a [`Self::floating_equality`].
    pub(crate) fn floating_equality_operands(&self) -> Option<&super::super::ExecutionOperands> {
        let K::Operation(BoundOperator::LogicalAnd, orders) = self.kind() else {
            return None;
        };

        match orders.as_ref() {
            [left, right] => match (left.kind(), right.kind()) {
                (
                    K::Operation(BoundOperator::LessEqual, operands),
                    K::Operation(BoundOperator::GreaterEqual, others),
                )
                | (
                    K::Operation(BoundOperator::GreaterEqual, operands),
                    K::Operation(BoundOperator::LessEqual, others),
                ) if operands == others => Some(operands),
                _ => None,
            },
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{ExecutionCondition, ExecutionConditionKind as K};
    
    use crate::ValueName;
    
    use bray_symbols::SymbolOrdinal;
    use std::sync::Arc;

    #[test]
    fn equality_polarity_keeps_guarded_trusted_evidence_composable() {
        use bray_bound_tree::BoundOperator;
        use std::collections::BTreeSet;

        let input = |ordinal| ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(ordinal))));
        let predicate = ExecutionCondition::new(K::Trusted(Arc::new(input(2))));

        for (operator, opposite) in [
            (BoundOperator::Equal, BoundOperator::NotEqual),
            (BoundOperator::NotEqual, BoundOperator::Equal),
        ] {
            let compare = |operator| ExecutionCondition::operation(operator, vec![input(0), input(1)]);

            let premise = ExecutionCondition::operation(
                BoundOperator::LogicalOr,
                vec![
                    ExecutionCondition::operation(BoundOperator::LogicalNot, vec![compare(opposite)]),
                    predicate.clone(),
                ],
            );

            let required =
                ExecutionCondition::operation(BoundOperator::LogicalOr, vec![compare(operator), predicate.clone()]);

            let facts = BTreeSet::from([(premise, true)]);

            assert_eq!(required.prove_trusted(&facts, &BTreeSet::new()), Some(true));

            assert_eq!(
                required.prove_trusted(&BTreeSet::new(), &facts),
                None,
                "ordinary occurrences cannot establish the guarded authority"
            );
        }
    }

    #[test]
    fn repeated_guard_qualification_has_one_exact_boolean_shape() {
        use bray_bound_tree::BoundOperator;
        use std::collections::BTreeSet;

        let guard = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(0))));
        let predicate = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(1))));

        let qualify = |clause| {
            ExecutionCondition::operation(
                BoundOperator::LogicalOr,
                vec![
                    ExecutionCondition::operation(BoundOperator::LogicalNot, vec![guard.clone()]),
                    clause,
                ],
            )
        };

        let expected = qualify(predicate.clone());
        let mut repeated = expected.clone();

        for _ in 0..4096 {
            repeated = qualify(repeated);
            assert_eq!(repeated, expected);
        }

        for guard_value in [false, true] {
            for predicate_value in [false, true] {
                let facts = BTreeSet::from([
                    (guard.clone(), guard_value),
                    (predicate.clone(), predicate_value),
                ]);

                assert_eq!(repeated.prove(&facts), Some(!guard_value || predicate_value));
            }
        }
    }

    #[test]
    fn boolean_grouping_is_canonical_without_unknown_complement_evidence() {
        use bray_bound_tree::BoundOperator;
        use std::collections::BTreeSet;

        let first = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(0))));
        let second = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(1))));
        let third = ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(2))));

        for operator in [BoundOperator::LogicalAnd, BoundOperator::LogicalOr] {
            let combine = |left, right| ExecutionCondition::operation(operator, vec![left, right]);

            assert_eq!(
                combine(combine(first.clone(), second.clone()), third.clone()),
                combine(third.clone(), combine(second.clone(), first.clone()))
            );

            let unknown_complement = combine(
                ExecutionCondition::unknown(),
                ExecutionCondition::operation(BoundOperator::LogicalNot, vec![ExecutionCondition::unknown()]),
            );

            assert_eq!(unknown_complement.prove(&BTreeSet::new()), None);

            assert_eq!(ExecutionCondition::operation(operator, vec![first.clone(); 300]), first);
        }
    }

    #[test]
    fn ordinary_complements_fold_without_manufacturing_qualified_truth() {
        use bray_bound_tree::BoundOperator;

        let input = |ordinal| ExecutionCondition::new(K::Input(ValueName::argument(SymbolOrdinal::new(ordinal))));
        let negate = |value| ExecutionCondition::operation(BoundOperator::LogicalNot, vec![value]);
        let compare = |operator| ExecutionCondition::operation(operator, vec![input(0), input(1)]);
        let trusted = ExecutionCondition::new(K::Trusted(Arc::new(input(2))));

        for operator in [BoundOperator::LogicalAnd, BoundOperator::LogicalOr] {
            let absorbing = ExecutionCondition::boolean(operator == BoundOperator::LogicalOr);

            for (positive, negative) in [
                (input(0), negate(input(0))),
                (compare(BoundOperator::Equal), compare(BoundOperator::NotEqual)),
            ] {
                assert_eq!(
                    ExecutionCondition::operation(operator, vec![positive.clone(), trusted.clone(), negative.clone(),]),
                    absorbing
                );

                assert_eq!(
                    ExecutionCondition::operation(
                        operator,
                        vec![
                            negative,
                            ExecutionCondition::operation(operator, vec![trusted.clone(), positive]),
                        ]
                    ),
                    absorbing
                );
            }

            for (positive, negative) in [
                (trusted.clone(), negate(trusted.clone())),
                (input(2), negate(trusted.clone())),
                (ExecutionCondition::unknown(), negate(ExecutionCondition::unknown())),
                (compare(BoundOperator::Less), compare(BoundOperator::GreaterEqual)),
            ] {
                assert!(
                    !matches!(
                        ExecutionCondition::operation(operator, vec![positive, negative]).kind(),
                        K::Boolean(_)
                    ),
                    "qualified, unknown and unordered pairs need evidence"
                );
            }

            let mut terms = (0..300).map(input).collect::<Vec<_>>();

            terms.push(negate(input(0)));

            assert_eq!(ExecutionCondition::operation(operator, terms), absorbing);
        }
    }
}
