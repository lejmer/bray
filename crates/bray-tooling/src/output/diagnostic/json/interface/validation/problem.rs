use bray_diagnostics::DiagnosticType;

use super::super::super::{DiagnosticProblemJson, DiagnosticTypeJson};
use super::super::identity::{
    DiagnosticArrayLengthJson, DiagnosticInterfaceSymbolIdentityJson, DiagnosticProblemFieldJson,
    DiagnosticProblemFieldValueJson,
};

pub(in crate::output::diagnostic::json) fn problem(
    reason: &'static str,
    context: impl IntoIterator<Item = DiagnosticProblemFieldJson>,
) -> DiagnosticProblemJson {
    DiagnosticProblemJson { reason, context: context.into_iter().collect() }
}

fn problem_count(name: &'static str, value: u32) -> DiagnosticProblemFieldJson {
    DiagnosticProblemFieldJson {
        name,
        value: DiagnosticProblemFieldValueJson::Count(u64::from(value)),
    }
}

pub(in crate::output::diagnostic::json) fn problem_count_u64(
    name: &'static str,
    value: u64,
) -> DiagnosticProblemFieldJson {
    DiagnosticProblemFieldJson {
        name,
        value: DiagnosticProblemFieldValueJson::Count(value),
    }
}

pub(in crate::output::diagnostic::json) fn problem_text(
    name: &'static str,
    value: impl Into<String>,
) -> DiagnosticProblemFieldJson {
    DiagnosticProblemFieldJson {
        name,
        value: DiagnosticProblemFieldValueJson::Text(value.into()),
    }
}

pub(in crate::output::diagnostic::json) fn problem_type(
    name: &'static str,
    value: &DiagnosticType,
) -> DiagnosticProblemFieldJson {
    DiagnosticProblemFieldJson {
        name,
        value: DiagnosticProblemFieldValueJson::Type(DiagnosticTypeJson::from_type(value)),
    }
}

pub(in crate::output::diagnostic::json) fn problem_types(
    name: &'static str,
    values: &[DiagnosticType],
) -> DiagnosticProblemFieldJson {
    DiagnosticProblemFieldJson {
        name,
        value: DiagnosticProblemFieldValueJson::Types(values.iter().map(DiagnosticTypeJson::from_type).collect()),
    }
}

pub(in crate::output::diagnostic::json) fn problem_array_length(
    name: &'static str,
    value: bray_diagnostics::DiagnosticArrayLength,
) -> DiagnosticProblemFieldJson {
    let value = match value {
        bray_diagnostics::DiagnosticArrayLength::Exact(value) => DiagnosticArrayLengthJson::Exact(value),
        bray_diagnostics::DiagnosticArrayLength::Symbolic => DiagnosticArrayLengthJson::Symbolic,
    };

    DiagnosticProblemFieldJson {
        name,
        value: DiagnosticProblemFieldValueJson::ArrayLength(value),
    }
}

fn problem_symbol_identity(
    name: &'static str,
    value: &bray_diagnostics::DiagnosticInterfaceSymbolIdentity,
) -> DiagnosticProblemFieldJson {
    DiagnosticProblemFieldJson {
        name,
        value: DiagnosticProblemFieldValueJson::SymbolIdentity(DiagnosticInterfaceSymbolIdentityJson::from_identity(
            value,
        )),
    }
}

pub(in crate::output::diagnostic::json) fn interface_symbol_graph_problem_json(
    value: &bray_diagnostics::DiagnosticInterfaceSymbolGraphProblem,
) -> DiagnosticProblemJson {
    use bray_diagnostics::DiagnosticInterfaceSymbolGraphProblem as Problem;

    match value {
        Problem::DuplicateInterface(interface) => {
            problem("duplicate_interface", [problem_count("interface", *interface)])
        }
        Problem::DuplicatePackage(package) => problem("duplicate_package", [problem_text("package", package.as_str())]),
        Problem::SymbolCapacityExceeded { actual, maximum } => problem(
            "symbol_capacity_exceeded",
            [
                DiagnosticProblemFieldJson {
                    name: "actual",
                    value: DiagnosticProblemFieldValueJson::Count(*actual),
                },
                DiagnosticProblemFieldJson {
                    name: "maximum",
                    value: DiagnosticProblemFieldValueJson::Count(*maximum),
                },
            ],
        ),
        Problem::DuplicateExternalIdentity(identity) => {
            problem("duplicate_external_identity", [problem_symbol_identity("identity", identity)])
        }
        Problem::RelationshipSymbolOutOfBounds { interface, symbol } => problem(
            "relationship_symbol_out_of_bounds",
            [
                problem_count("interface", *interface),
                problem_count("symbol", *symbol),
            ],
        ),
        Problem::InvalidRelationshipKinds { relationship, owner, member } => problem(
            "invalid_relationship_kinds",
            [
                problem_text("relationship", relationship.as_str()),
                problem_text("owner_kind", owner.as_str()),
                problem_text("member_kind", member.as_str()),
            ],
        ),
        Problem::RelationshipContainmentMismatch { owner, member } => problem(
            "relationship_containment_mismatch",
            [
                problem_count("owner", *owner),
                problem_count("member", *member),
            ],
        ),
        Problem::NonCanonicalRelationshipOrdinal { relationship, owner, expected, actual } => problem(
            "non_canonical_relationship_ordinal",
            [
                problem_text("relationship", relationship.as_str()),
                problem_count("owner", *owner),
                DiagnosticProblemFieldJson {
                    name: "expected",
                    value: DiagnosticProblemFieldValueJson::Count(*expected),
                },
                problem_count("actual", *actual),
            ],
        ),
        Problem::MissingContainment { symbol, kind } => problem(
            "missing_containment",
            [
                problem_count("symbol", *symbol),
                problem_text("symbol_kind", kind.as_str()),
            ],
        ),
        Problem::DuplicateContainment { symbol, kind } => problem(
            "duplicate_containment",
            [
                problem_count("symbol", *symbol),
                problem_text("symbol_kind", kind.as_str()),
            ],
        ),
        Problem::LookupOwnerOutOfBounds { interface, owner } => problem(
            "lookup_owner_out_of_bounds",
            [
                problem_count("interface", *interface),
                problem_count("owner", *owner),
            ],
        ),
        Problem::InvalidLookupOwner { owner, kind } => problem(
            "invalid_lookup_owner",
            [
                problem_count("owner", *owner),
                problem_text("symbol_kind", kind.as_str()),
            ],
        ),
        Problem::MissingLookupTarget(identity) => {
            problem("missing_lookup_target", [problem_symbol_identity("identity", identity)])
        }
        Problem::DuplicateLookupName { owner, name } => problem(
            "duplicate_lookup_name",
            [
                problem_count("owner", *owner),
                problem_text("name", name.as_str()),
            ],
        ),
        Problem::UnsupportedSymbolKind(kind) => {
            problem("unsupported_symbol_kind", [problem_text("symbol_kind", kind.as_str())])
        }
        Problem::InvalidRecordRelationships { symbol, kind } => problem(
            "invalid_record_relationships",
            [
                problem_count("symbol", *symbol),
                problem_text("symbol_kind", kind.as_str()),
            ],
        ),
        Problem::SurfaceNonLibraryProduct => problem("surface_non_library_product", []),
        Problem::SurfaceDependencyCountOverflow => problem("surface_dependency_count_overflow", []),
        Problem::SurfaceDuplicateDependencyPackage(package) => problem(
            "surface_duplicate_dependency_package",
            [problem_text("package", package.as_str())],
        ),
        Problem::SurfaceNonCanonicalSymbolOrder { previous, current } => problem(
            "surface_non_canonical_symbol_order",
            [
                problem_count("previous", *previous),
                problem_count("current", *current),
            ],
        ),
        Problem::SurfaceIdentity(cause) => problem("surface_identity", identity_surface_problem_fields(*cause)),
        Problem::SurfaceRelationshipSymbolOutOfBounds(relationship) => {
            problem("surface_relationship_symbol_out_of_bounds", relationship_fields(*relationship))
        }
        Problem::SurfaceInvalidRelationship(relationship) => {
            problem("surface_invalid_relationship", relationship_fields(*relationship))
        }
        Problem::SurfaceDuplicateRelationshipPosition(relationship) => {
            problem("surface_duplicate_relationship_position", relationship_fields(*relationship))
        }
        Problem::SurfaceExportOwnerOutOfBounds(owner) => {
            problem("surface_export_owner_out_of_bounds", [problem_count("owner", *owner)])
        }
        Problem::SurfaceInvalidExportOwner(owner) => {
            problem("surface_invalid_export_owner", [problem_count("owner", *owner)])
        }
        Problem::SurfaceExportTargetOutOfBounds(target) => {
            problem("surface_export_target_out_of_bounds", [problem_count("target", *target)])
        }
        Problem::SurfaceDependencyOutOfBounds(dependency) => {
            problem("surface_dependency_out_of_bounds", [problem_count("dependency", *dependency)])
        }
        Problem::SurfaceDependencyKeyPackageMismatch(dependency) => problem(
            "surface_dependency_key_package_mismatch",
            [problem_count("dependency", *dependency)],
        ),
        Problem::SurfaceInvalidDirectExportTarget(target) => {
            problem("surface_invalid_direct_export_target", [problem_count("target", *target)])
        }
        Problem::SurfaceDirectExportVisibilityMismatch { name, expected_public, actual_public } => problem(
            "surface_direct_export_visibility_mismatch",
            [
                problem_text("name", name.as_str()),
                DiagnosticProblemFieldJson {
                    name: "expected_public",
                    value: DiagnosticProblemFieldValueJson::Boolean(*expected_public),
                },
                DiagnosticProblemFieldJson {
                    name: "actual_public",
                    value: DiagnosticProblemFieldValueJson::Boolean(*actual_public),
                },
            ],
        ),
        Problem::SurfaceDuplicateExportName { owner, name } => problem(
            "surface_duplicate_export_name",
            [
                problem_count("owner", *owner),
                problem_text("name", name.as_str()),
            ],
        ),
    }
}

fn identity_surface_problem_fields(
    problem: bray_diagnostics::DiagnosticInterfaceIdentitySurfaceProblem,
) -> Vec<DiagnosticProblemFieldJson> {
    use bray_diagnostics::DiagnosticInterfaceIdentitySurfaceProblem as Problem;

    let mut fields = vec![problem_text("cause", problem.as_str())];

    match problem {
        Problem::Empty | Problem::SymbolCountOverflow => {}
        Problem::NonCanonicalSymbolId { expected, actual } => {
            fields.push(problem_count("expected", expected));
            fields.push(problem_count("actual", actual));
        }
        Problem::MissingPackageRoot { actual } => {
            fields.push(problem_text("actual_kind", actual.as_str()));
        }
        Problem::PackageRootHasContainer { container } => {
            fields.push(problem_count("container", container));
        }
        Problem::PackageIdentityMismatch { symbol } | Problem::MissingContainer { symbol } => {
            fields.push(problem_count("symbol", symbol));
        }
        Problem::SymbolKindMismatch { symbol, declared, keyed } => {
            fields.push(problem_count("symbol", symbol));
            fields.push(problem_text("declared_kind", declared.as_str()));
            fields.push(problem_text("keyed_kind", keyed.as_str()));
        }
        Problem::DuplicateExternalKey { first, duplicate } => {
            fields.push(problem_count("first", first));
            fields.push(problem_count("duplicate", duplicate));
        }
        Problem::InvalidContainer { symbol, container } | Problem::ContainerKeyMismatch { symbol, container } => {
            fields.push(problem_count("symbol", symbol));
            fields.push(problem_count("container", container));
        }
        Problem::UnexpectedRoot { symbol, kind } => {
            fields.push(problem_count("symbol", symbol));
            fields.push(problem_text("symbol_kind", kind.as_str()));
        }
    }

    fields
}

fn relationship_fields(
    relationship: bray_diagnostics::DiagnosticInterfaceRelationship,
) -> [DiagnosticProblemFieldJson; 6] {
    let position = match relationship.position() {
        bray_diagnostics::DiagnosticCallablePosition::NamedOnly => "named_only",
        bray_diagnostics::DiagnosticCallablePosition::PositionalOrNamed => "positional_or_named",
    };

    [
        problem_text("relationship", relationship.kind().as_str()),
        problem_count("owner", relationship.owner()),
        problem_count("member", relationship.member()),
        problem_count("ordinal", relationship.ordinal()),
        problem_text("position", position),
        problem_text(
            "allows_mutation",
            if relationship.allows_mutation() {
                "true"
            } else {
                "false"
            },
        ),
    ]
}

pub(in crate::output::diagnostic::json) fn interface_semantic_problem_json(
    value: &bray_diagnostics::DiagnosticInterfaceSemanticProblem,
) -> DiagnosticProblemJson {
    use bray_diagnostics::DiagnosticInterfaceSemanticProblem as Problem;

    match value {
        Problem::UnresolvedSymbol(reference) => interface_symbol_reference_problem("unresolved_symbol", reference),
        Problem::InvalidSymbolKind(reference) => interface_symbol_reference_problem("invalid_symbol_kind", reference),
        Problem::UnresolvedValueGraph => problem("unresolved_value_graph", []),
        Problem::SubstitutionArgumentCount { parameters, arguments } => problem(
            "substitution_argument_count",
            [
                problem_count_u64("parameters", *parameters),
                problem_count_u64("arguments", *arguments),
            ],
        ),
        Problem::SubstitutionArgumentKind { ordinal, expected, actual } => problem(
            "substitution_argument_kind",
            [
                problem_count("ordinal", *ordinal),
                problem_text("expected", expected.as_str()),
                problem_text("actual", actual.as_str()),
            ],
        ),
        Problem::SubstitutionOrdinalOverflow => problem("substitution_ordinal_overflow", []),
        Problem::ConflictingCoherenceParticipant => problem("conflicting_coherence_participant", []),
        Problem::SemanticContent(value) => semantic_content_problem_json(value),
    }
}

fn interface_symbol_reference_problem(
    reason: &'static str,
    reference: &bray_diagnostics::DiagnosticInterfaceSymbolReference,
) -> DiagnosticProblemJson {
    use bray_diagnostics::DiagnosticInterfaceSymbolReference as Reference;

    let context = match reference {
        Reference::Local(symbol) => vec![
            problem_text("reference_kind", "local"),
            problem_count("symbol", *symbol),
        ],
        Reference::Dependency { dependency, identity } => vec![
            problem_text("reference_kind", "dependency"),
            problem_count("dependency", *dependency),
            problem_symbol_identity("identity", identity),
        ],
        Reference::CompilerKnown(identity) => {
            vec![
                problem_text("reference_kind", "compiler_known"),
                problem_symbol_identity("identity", identity),
            ]
        }
    };

    problem(reason, context)
}

fn semantic_content_problem_json(value: &bray_diagnostics::DiagnosticSemanticContentProblem) -> DiagnosticProblemJson {
    use bray_diagnostics::DiagnosticSemanticContentProblem as Problem;

    match value {
        Problem::CapacityExhausted { value_kind } => problem(
            "semantic_content_capacity_exhausted",
            [problem_text("value_kind", value_kind.as_str())],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::interface_symbol_graph_problem_json;
    use bray_diagnostics::DiagnosticInterfaceSymbolGraphProblem;

    #[test]
    fn visibility_mismatches_retain_their_name_and_both_boolean_values_in_json() {
        let value = interface_symbol_graph_problem_json(
            &DiagnosticInterfaceSymbolGraphProblem::SurfaceDirectExportVisibilityMismatch {
                name: bray_testing::diagnostic_name("Widget"),
                expected_public: true,
                actual_public: false,
            },
        );

        let value = serde_json::to_value(value).expect("fixture JSON must serialize");

        assert_eq!(
            value,
            serde_json::json!({
                "reason": "surface_direct_export_visibility_mismatch",
                "context": [
                    {"name": "name", "value": {"kind": "text", "value": "Widget"}},
                    {"name": "expected_public", "value": {"kind": "boolean", "value": true}},
                    {"name": "actual_public", "value": {"kind": "boolean", "value": false}}
                ]
            })
        );
    }
}
