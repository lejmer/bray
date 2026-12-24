use super::super::model::{InterfaceSemanticRecordKind, InterfaceSemantics};
use super::model::{InterfaceSemanticCommitError, InterfaceSemanticIdRemap};
use super::remap::{commit_fragment, extend_records, normalize_records};

/// Commits declaration-owned semantic fragments onto one package-wide value table.
///
/// The caller supplies fragments in stable symbol order. Package-level implementation,
/// compatibility, runtime, and provenance records belong in `base`.
pub fn commit_interface_semantic_fragments(
    mut base: InterfaceSemantics,
    fragments: impl IntoIterator<Item = (InterfaceSemantics, InterfaceSemanticIdRemap)>,
) -> Result<InterfaceSemantics, InterfaceSemanticCommitError> {
    let committed = fragments
        .into_iter()
        .map(|(fragment, remap)| commit_fragment(fragment, &remap))
        .collect::<Result<Vec<_>, _>>()?;

    extend_records(
        &mut base.constraints,
        committed.iter().flat_map(|fragment| fragment.constraints.iter().cloned()),
    );

    extend_records(
        &mut base.callable_contracts,
        committed
            .iter()
            .flat_map(|fragment| fragment.callable_contracts.iter().cloned()),
    );

    extend_records(
        &mut base.call_facts,
        committed.iter().flat_map(|fragment| fragment.call_facts.iter().cloned()),
    );

    extend_records(
        &mut base.type_requirements,
        committed.iter().flat_map(|fragment| fragment.type_requirements.iter().cloned()),
    );

    extend_records(
        &mut base.trait_refinements,
        committed.iter().flat_map(|fragment| fragment.trait_refinements.iter().cloned()),
    );

    extend_records(
        &mut base.generic_needs,
        committed.iter().flat_map(|fragment| fragment.generic_needs.iter().cloned()),
    );

    extend_records(
        &mut base.callable_signatures,
        committed
            .iter()
            .flat_map(|fragment| fragment.callable_signatures.iter().cloned()),
    );

    extend_records(
        &mut base.generic_declarations,
        committed
            .iter()
            .flat_map(|fragment| fragment.generic_declarations.iter().cloned()),
    );

    extend_records(
        &mut base.callable_parameter_defaults,
        committed
            .iter()
            .flat_map(|fragment| fragment.callable_parameter_defaults.iter().cloned()),
    );

    extend_records(
        &mut base.predicate_definitions,
        committed
            .iter()
            .flat_map(|fragment| fragment.predicate_definitions.iter().cloned()),
    );

    extend_records(
        &mut base.declared_types,
        committed.iter().flat_map(|fragment| fragment.declared_types.iter().cloned()),
    );

    extend_records(
        &mut base.type_representations,
        committed
            .iter()
            .flat_map(|fragment| fragment.type_representations.iter().cloned()),
    );

    extend_records(
        &mut base.declaration_templates,
        committed
            .iter()
            .flat_map(|fragment| fragment.declaration_templates.iter().cloned()),
    );

    normalize_records(
        &mut base.constraints,
        InterfaceSemanticRecordKind::GenericConstraint,
        |left, right| left.owner == right.owner && left.constraint.ordinal() == right.constraint.ordinal(),
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.callable_contracts,
        InterfaceSemanticRecordKind::CallableContracts,
        |left, right| left.owner == right.owner,
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.call_facts,
        InterfaceSemanticRecordKind::CallFacts,
        |left, right| left.owner == right.owner,
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.type_requirements,
        InterfaceSemanticRecordKind::TypeRequirements,
        |left, right| left.owner == right.owner,
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.trait_refinements,
        InterfaceSemanticRecordKind::TraitRefinement,
        |left, right| left.owner == right.owner,
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.generic_needs,
        InterfaceSemanticRecordKind::GenericNeeds,
        |left, right| left.owner == right.owner,
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.callable_signatures,
        InterfaceSemanticRecordKind::CallableSignature,
        |left, right| left.owner == right.owner,
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.generic_declarations,
        InterfaceSemanticRecordKind::GenericDeclaration,
        |left, right| left.owner == right.owner,
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.callable_parameter_defaults,
        InterfaceSemanticRecordKind::CallableParameterDefault,
        |left, right| left.parameter == right.parameter,
        |record| record.parameter.clone(),
    )?;

    normalize_records(
        &mut base.predicate_definitions,
        InterfaceSemanticRecordKind::PredicateDefinition,
        |left, right| left.signature().owner() == right.signature().owner(),
        |record| record.signature().owner(),
    )?;

    normalize_records(
        &mut base.declared_types,
        InterfaceSemanticRecordKind::DeclaredType,
        |left, right| left.owner == right.owner,
        |record| record.owner.clone(),
    )?;

    normalize_records(
        &mut base.type_representations,
        InterfaceSemanticRecordKind::TypeRepresentation,
        |left, right| left.subject() == right.subject(),
        |record| record.subject(),
    )?;

    normalize_records(
        &mut base.declaration_templates,
        InterfaceSemanticRecordKind::DeclarationTemplate,
        |left, right| left.owner() == right.owner() && left.kind() == right.kind() && left.ordinal() == right.ordinal(),
        |record| record.owner.clone(),
    )?;

    Ok(base)
}
