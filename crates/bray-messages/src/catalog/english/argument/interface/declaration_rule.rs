use bray_diagnostics::DiagnosticInterfaceDeclarationRule as Rule;

/// Returns the English predicate for a broken package-interface declaration rule.
///
/// The phrase follows the validation context, such as "package-interface callable signature record 0 gives a callable
/// signature to a declaration that is not callable".
pub(super) const fn format_english_interface_declaration_rule(rule: Rule) -> &'static str {
    match rule {
        Rule::ExecutionRequirementArguments => "passes arguments to an execution requirement predicate",
        Rule::ExecutionRequirementKind => "names an execution requirement through a symbol that is not a predicate",
        Rule::SignatureTypeNotCallable => "gives a callable signature a type that is not a callable type",
        Rule::SignatureAccessPathRoot => {
            "gives a callable signature a contract clause that names an input it does not have"
        }
        Rule::DependencyKeyPackageMismatch => {
            "names a dependency symbol whose key belongs to a package other than that dependency"
        }
        Rule::ReceiverParameterKind => "names a receiver through a symbol that is not a receiver parameter",
        Rule::CallableParameterKind => "names a callable parameter through a symbol that is not a callable parameter",
        Rule::PredicateParameterKind => {
            "names a predicate parameter through a symbol that is not a predicate parameter"
        }
        Rule::TraitTypeMemberKind => "names a trait type member through a symbol that is not a trait type member",
        Rule::TraitConstantMemberKind => {
            "names a trait constant member through a symbol that is not a trait constant member"
        }
        Rule::TraitCallableMemberKind => "names a trait function through a symbol that is not a function of a trait",
        Rule::TraitPredicateMemberKind => "names a trait predicate through a symbol that is not a predicate of a trait",
        Rule::ParameterOwner => "names a parameter that its declaration does not own",
        Rule::TraitMemberOwner => "names a trait member that the applied trait does not own",
        Rule::TraitApplicationNotTrait => "applies a symbol that is not a trait as a trait",
        Rule::RefinementOwnerNotTrait => "gives a refined trait to a declaration that is not a trait",
        Rule::RecordOrder => "is not in strictly increasing key order after the previous record",
        Rule::CoherenceOrder => "lists coherence records out of strictly increasing order",
        Rule::ProvenanceOrder => "lists provenance records out of strictly increasing order",
        Rule::RepresentationOwnerKind => {
            "gives a type representation to a declaration that is neither a struct nor a union"
        }
        Rule::RepresentationRecovered => {
            "exports a type representation whose contract was derived after error recovery"
        }
        Rule::RepresentationAlignment => "gives a type representation an alignment that is not a power of two",
        Rule::RepresentationPacking => "gives a type representation a packing that is not a power of two",
        Rule::UnionTagsOnNonUnion => "gives union tags to the representation of a type that is not a union",
        Rule::UnionTagVariantKind => "tags a symbol that is not a union variant",
        Rule::UnionTagVariantOwner => "tags a variant that its union does not own",
        Rule::CopyDependenciesEmpty => "makes copying conditional without naming any copy dependency",
        Rule::CopyDependencyOrder => "lists copy dependencies out of strictly increasing order",
        Rule::CopyDependenciesWithoutConditionalCopy => {
            "names copy dependencies for a copy contract that is not conditional"
        }
        Rule::CopyDependencyKind => "names a copy dependency that is not a generic type parameter",
        Rule::CopyDependencyOwner => "names a copy dependency that its type does not declare as a generic parameter",
        Rule::CoherenceEmpty => "lists no implementations in a coherence record",
        Rule::CoherenceImplementationOrder => "lists coherence implementations out of strictly increasing order",
        Rule::ProvenanceRange => "gives a provenance range that starts after it ends",
        Rule::RuntimeRequirementRuntime => "names a runtime in an exported runtime requirement",
        Rule::RuntimeRequirementRoles => "names runtime roles in an exported runtime requirement",
        Rule::FramesWithoutFrameAbi => "lists runtime frames without a frame calling convention",
        Rule::FrameAbiWithoutFrames => "names a frame calling convention without runtime frames",
        Rule::StructureShapeOnUnion => "gives a union a structure storage shape",
        Rule::UnionShapeOnStruct => "gives a struct a union storage shape",
        Rule::StorageFieldKind => "lists a stored field through a symbol that is not a struct field",
        Rule::StorageVariantKind => "lists a stored union variant through a symbol that is not a union variant",
        Rule::StoragePayloadFieldKind => {
            "lists a stored payload field through a symbol that is not a union payload field"
        }
        Rule::StorageMemberOwner => "lists a storage member that its containing declaration does not own",
        Rule::SignatureOwnerNotCallable => "gives a callable signature to a declaration that is not callable",
        Rule::SignatureParameterCount => {
            "gives a callable signature a different number of parameters than its callable type"
        }
        Rule::SignatureResultMismatch => {
            "gives a callable signature a result type that differs from the result type of its callable type"
        }
        Rule::SignatureParametersMismatch => {
            "lists signature parameters that differ from the declared parameters of the callable"
        }
        Rule::ReceiverDuplicate => "declares more than one receiver parameter for a callable",
        Rule::ReceiverMismatch => {
            "gives a callable signature a receiver that differs from the declared receiver parameter"
        }
        Rule::GenericOwnerKind => "gives generic parameters to a declaration that cannot take generic arguments",
        Rule::GenericParametersNotAdmitted => "lists generic parameters for a declaration that admits none",
        Rule::GenericParameterKind => "names a generic parameter through a symbol that is not a generic parameter",
        Rule::GenericParameterOwner => "names a generic parameter that its declaration does not own",
        Rule::GenericParametersMismatch => {
            "lists generic parameters that differ from the declared generic parameters of the declaration"
        }
        Rule::ClauseOrder => "lists contract clauses out of strictly increasing ordinal order",
        Rule::ClauseOrdinalDuplicate => "gives two contract clauses the same ordinal",
        Rule::ClauseWithoutPredicate => "omits the predicate of a contract clause that is not static",
        Rule::AssertionMessageNotString => "gives an assertion a message that is not a string constant",
        Rule::ExecutionRequirementOutsideExecutionDomain => {
            "uses an execution requirement in a predicate outside the execution domain"
        }
        Rule::ExecutionDomainWithoutRequirement => {
            "places a predicate in the execution domain without using an execution requirement"
        }
        Rule::AssertionOutsideValueDomain => "asserts a predicate outside the value domain",
        Rule::EmptyPromise => "gives a promise neither properties nor access clauses",
        Rule::TrustedCapabilityOrder => "lists trusted capabilities out of strictly increasing ordinal order",
        Rule::DefaultParameterKind => "gives a default to a symbol that is not a callable parameter",
        Rule::DefaultWithoutProvider => "marks a parameter default present when no default provider is declared",
        Rule::ProviderWithoutDefault => "marks a parameter default absent when a default provider is declared",
        Rule::ImplementationCoherenceMismatch => {
            "lists coherence records for an implementation that differ from the records that list the implementation"
        }
        Rule::PredicateDefinitionRecovered => "exports a predicate definition that was recovered from an error",
        Rule::PredicateDefinitionTrusted => "marks a defined predicate as trusted although its meaning is checked",
        Rule::PredicateDefinitionUntrusted => {
            "leaves an opaque predicate unmarked as trusted although nothing checks its meaning"
        }
        Rule::PredicateDefinitionOwnerKind => {
            "gives a predicate definition to a declaration whose kind its definition state does not admit"
        }
        Rule::PredicateParametersMismatch => {
            "lists predicate parameters that differ from the declared predicate parameters"
        }
        Rule::ProvenanceDocumentEmpty => "gives a provenance record an empty document name",
        Rule::CoherenceOmitsImplementation => {
            "refers an implementation to a coherence record that does not list the implementation"
        }
        Rule::DirectoryRecordOwner => "lists a record under an owner that the record does not name",
        Rule::DirectoryRecordSection => "lists a record in a section that does not hold that record kind",
        Rule::DirectoryRecordMissing => "lists no record for an owner that requires exactly one",
        Rule::DirectoryTemplateRecords => {
            "lists declaration template entries that do not name each template record exactly once"
        }
        Rule::ModuleOwnerNotPackage => "gives a module key an owner that is not a package",
        Rule::ExternalDeclarationKind => "names an external declaration of a kind that another package cannot declare",
        Rule::CompilerKnownDeclarationKind => "names a compiler-known declaration of a kind that source cannot declare",
        Rule::CompilerKnownKeyNotIdentifier => {
            "names a compiler-known declaration by a key that is not a catalog identifier"
        }
        Rule::SynthesizedOrdinalRequired => "omits the ordinal of a synthesized symbol whose role numbers its symbols",
        Rule::SynthesizedOrdinalForbidden => {
            "gives an ordinal to a synthesized symbol whose role names a single symbol"
        }
        Rule::CompilerKnownReferenceDepth => "builds a compiler-known reference from more than 256 key components",
        Rule::CompilerKnownReferenceRoot => {
            "gives a compiler-known reference a key that leads to no compiler-known declaration"
        }
        Rule::ConstantBodyOwnerNotCallable => "gives a constant callable body to a declaration that is not callable",
        Rule::ModuleKeyKind => "gives a module key to a symbol that is not a module",
        Rule::PackageKeyKind => "gives a package key to a symbol that is not a package",
        Rule::PackageKeyContainer => "gives a package key to a symbol that has a container",
        Rule::SynthesizedKeyKind => "gives a symbol a synthesized key whose role produces another kind",
        Rule::DirectoryRecordDuplicate => "lists more than one record of one kind for an owner",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::DiagnosticInterfaceDeclarationRule;

    use super::format_english_interface_declaration_rule;
    use crate::catalog::{forbidden_ordinary_diagnostic_term, vague_predicate};

    #[test]
    fn every_rule_renders_as_distinct_plain_english() {
        let mut phrases = BTreeSet::new();

        for rule in DiagnosticInterfaceDeclarationRule::ALL {
            let phrase = format_english_interface_declaration_rule(*rule);
            let message = format!("package-interface callable signature record 0 {phrase}");

            assert!(!phrase.is_empty(), "{rule:?}");
            assert!(phrases.insert(phrase), "{rule:?} repeats another phrase: {phrase}");
            assert!(!phrase.split(' ').any(|word| word == "or"), "{rule:?}: {message}");
            assert!(!message.contains('_'), "{rule:?}: {message}");
            assert_eq!(forbidden_ordinary_diagnostic_term(&message), None, "{rule:?}: {message}");
            assert_eq!(vague_predicate(&message), None, "{rule:?}: {message}");
        }
    }
}
