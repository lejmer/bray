use bray_diagnostics::{DiagnosticInterfaceSemanticRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};

/// Returns the English predicate for a broken package-interface semantic rule.
///
/// The phrase follows the validation context, such as "package-interface semantic record directory section lists
/// execution evidence out of strictly increasing obligation order".
pub(super) const fn format_english_interface_semantic_rule(rule: Rule) -> &'static str {
    match rule {
        Rule::CallTargetNotCallable => "names a callable instance whose definition is not callable",
        Rule::SubstitutionOwner => "applies a substitution that belongs to a different declaration than its definition",
        Rule::ExecutionContractWithoutSignature => {
            "declares execution semantics for a callable that has no callable signature"
        }
        Rule::DomainOrdinalOrder => "numbers execution domains out of consecutive order from zero",
        Rule::PostconditionOrdinalOrder => "numbers execution postconditions out of consecutive order from zero",
        Rule::PromisesWithoutContract => "promises execution properties for a callable that has no callable contract",
        Rule::PhasePropertiesMismatch => {
            "gives a callable type phase execution properties that differ from the phase execution properties of its contract"
        }
        Rule::PhasePromiseUndeclared => "promises execution in a callable type that its contract does not declare",
        Rule::PropertyWithoutDomain => {
            "declares an execution property that no execution domain with only the preconditions provides"
        }
        Rule::TermParameterKind => "uses an execution condition parameter that is not a generic constant parameter",
        Rule::TermArgumentOutOfRange => "uses an execution condition argument past the inputs of the callable",
        Rule::TermVariantKind => "tests an execution condition variant through a symbol that is not a union variant",
        Rule::TermPredicateKind => "calls an execution condition predicate through a symbol that is not a predicate",
        Rule::TermDefaultKind => "takes an omitted argument from a symbol that is not the default of a parameter",
        Rule::TermKindUnsupported => "uses a term kind that an execution condition cannot hold",
        Rule::TermCycle => "contains a cycle among execution condition terms",
        Rule::ProjectionFieldKind => "projects a product field through a symbol that is not a struct field",
        Rule::ProjectionPayloadFieldKind => {
            "projects a union payload through a symbol that is not a union payload field"
        }
        Rule::ProjectionPayloadFieldOwner => "projects a union payload field that its variant does not own",
        Rule::PromiseEntryWithoutCondition => "gives an execution promise an entry predicate without a condition",
        Rule::PromiseWithoutDomain => {
            "promises something that no execution domain with the same entry conditions provides"
        }
        Rule::ConditionalClauseRole => {
            "states a clause under a static guard that says nothing about how a call completes"
        }
    }
}

/// Returns the English location of a broken semantic rule, starting with a comma.
pub(super) fn format_english_interface_semantic_subject(subject: Subject) -> String {
    match subject {
        Subject::Declaration(declaration) => format!(", concerning declaration {declaration}"),
        Subject::ConstantTerm(term) => format!(", concerning constant term {term}"),
        Subject::Type(ty) => format!(", concerning type {ty}"),
        Subject::Parameter(parameter) => format!(", concerning parameter {parameter}"),
        Subject::ConstantValue(value) => format!(", concerning constant value {value}"),
        Subject::Operand(operand) => format!(", concerning operand {operand}"),
        Subject::Value(value) => format!(", concerning value {value}"),
        Subject::Operation(operation) => format!(", concerning operation {operation}"),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::DiagnosticInterfaceSemanticRule;

    use super::format_english_interface_semantic_rule;
    use crate::catalog::{forbidden_ordinary_diagnostic_term, vague_predicate};

    #[test]
    fn every_rule_renders_as_distinct_plain_english() {
        let mut phrases = BTreeSet::new();

        for rule in DiagnosticInterfaceSemanticRule::ALL {
            let phrase = format_english_interface_semantic_rule(*rule);
            let message = format!("package-interface semantic record directory section {phrase}");

            assert!(!phrase.is_empty(), "{rule:?}");
            assert!(phrases.insert(phrase), "{rule:?} repeats another phrase: {phrase}");
            assert!(!phrase.split(' ').any(|word| word == "or"), "{rule:?}: {message}");
            assert!(!message.contains('_'), "{rule:?}: {message}");
            assert_eq!(forbidden_ordinary_diagnostic_term(&message), None, "{rule:?}: {message}");
            assert_eq!(vague_predicate(&message), None, "{rule:?}: {message}");
        }
    }
}
