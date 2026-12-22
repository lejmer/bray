use bray_diagnostics::DiagnosticInterfaceDeclarationRule as Rule;
use bray_symbols::SymbolKind;

use crate::InterfaceValidationField as Field;
use crate::semantic::codec::{broken_declaration_rule, missing_slot, unsupported};
use crate::semantic::validation::lookup::declaration_subject;
use crate::{InterfaceSymbolReference, InterfaceValidationError, PackageInterfaceSurface};

pub(in crate::semantic::validation) fn validate_owned_parameter(
    owner: &InterfaceSymbolReference,
    parameter: &InterfaceSymbolReference,
    expected_kind: SymbolKind,
    surface: &PackageInterfaceSurface,
) -> Result<(), InterfaceValidationError> {
    let (kind_rule, owner_rule) = match expected_kind {
        SymbolKind::ReceiverParameter => (Rule::ReceiverParameterKind, Rule::ParameterOwner),
        SymbolKind::CallableParameter => (Rule::CallableParameterKind, Rule::ParameterOwner),
        SymbolKind::PredicateParameter => (Rule::PredicateParameterKind, Rule::ParameterOwner),
        SymbolKind::TraitTypeMember => (Rule::TraitTypeMemberKind, Rule::TraitMemberOwner),
        SymbolKind::TraitConstantMember => (Rule::TraitConstantMemberKind, Rule::TraitMemberOwner),
        SymbolKind::TraitCallableMember => (Rule::TraitCallableMemberKind, Rule::TraitMemberOwner),
        SymbolKind::TraitPredicateMember => (Rule::TraitPredicateMemberKind, Rule::TraitMemberOwner),
        kind => panic!("owned parameter validation has no rule for {kind:?} members"),
    };

    let subject = declaration_subject(parameter);

    if validate_symbol_kind(parameter, surface)? != expected_kind {
        return Err(broken_declaration_rule(kind_rule, subject));
    }

    if !reference_is_owned_by(parameter, owner, surface)? {
        return Err(broken_declaration_rule(owner_rule, subject));
    }

    Ok(())
}

pub(super) fn reference_is_owned_by(
    member: &InterfaceSymbolReference,
    owner: &InterfaceSymbolReference,
    surface: &PackageInterfaceSurface,
) -> Result<bool, InterfaceValidationError> {
    match (member, owner) {
        (InterfaceSymbolReference::CompilerKnown(_), InterfaceSymbolReference::CompilerKnown(_)) => Ok(true),
        (InterfaceSymbolReference::CompilerKnown(_), _) | (_, InterfaceSymbolReference::CompilerKnown(_)) => Ok(false),
        _ => Ok(reference_owner(member, surface)? == Some(reference_key(owner, surface)?)),
    }
}

pub(in crate::semantic::validation) fn relationship_members(
    surface: &PackageInterfaceSurface,
    owner: bray_symbols::InterfaceSymbolId,
    relationship_kind: bray_symbols::SymbolRelationshipKind,
    member_kind: SymbolKind,
) -> Vec<InterfaceSymbolReference> {
    surface
        .relationships_for(owner, relationship_kind)
        .iter()
        .filter_map(|relationship| {
            let member = surface.symbols().symbol(relationship.member())?;

            (member.kind() == member_kind).then_some(InterfaceSymbolReference::Local(relationship.member()))
        })
        .collect::<Vec<_>>()
}

pub(super) fn reference_owner<'surface>(
    reference: &'surface InterfaceSymbolReference,
    surface: &'surface PackageInterfaceSurface,
) -> Result<Option<&'surface bray_symbols::ExternalSymbolKey>, InterfaceValidationError> {
    Ok(reference_key(reference, surface)?.owner())
}

pub(in crate::semantic::validation) fn reference_key<'surface>(
    reference: &'surface InterfaceSymbolReference,
    surface: &'surface PackageInterfaceSurface,
) -> Result<&'surface bray_symbols::ExternalSymbolKey, InterfaceValidationError> {
    match reference {
        InterfaceSymbolReference::Local(id) => local_symbol_entry(*id, surface).map(|symbol| symbol.key()),
        InterfaceSymbolReference::Dependency { key, .. } => Ok(key),
        InterfaceSymbolReference::CompilerKnown(_) => Err(unsupported_reference_shape()),
    }
}

pub(in crate::semantic::validation) fn local_symbol(
    reference: &InterfaceSymbolReference,
) -> Result<bray_symbols::InterfaceSymbolId, InterfaceValidationError> {
    match reference {
        InterfaceSymbolReference::Local(symbol) => Ok(*symbol),
        InterfaceSymbolReference::Dependency { .. } | InterfaceSymbolReference::CompilerKnown(_) => {
            Err(unsupported_reference_shape())
        }
    }
}

pub(in crate::semantic::validation) fn validate_symbol(
    reference: &InterfaceSymbolReference,
    symbol_count: usize,
    dependency_count: usize,
) -> Result<(), InterfaceValidationError> {
    match reference {
        InterfaceSymbolReference::Local(id) => validate_index(Field::Declaration, id.raw(), symbol_count),
        InterfaceSymbolReference::Dependency { dependency, .. } => {
            validate_index(Field::Dependency, dependency.raw(), dependency_count)
        }
        InterfaceSymbolReference::CompilerKnown(_) => Ok(()),
    }
}

pub(in crate::semantic::validation) fn validate_symbol_kind(
    reference: &InterfaceSymbolReference,
    surface: &PackageInterfaceSurface,
) -> Result<SymbolKind, InterfaceValidationError> {
    match reference {
        InterfaceSymbolReference::Local(id) => local_symbol_entry(*id, surface).map(|symbol| symbol.kind()),
        InterfaceSymbolReference::Dependency { dependency: id, key } => {
            let dependencies = surface.dependencies();

            let Some(dependency) = id.to_index().and_then(|index| dependencies.get(index)) else {
                return Err(missing_slot(
                    crate::InterfaceValidationField::Dependency,
                    id.raw(),
                    dependencies.len(),
                ));
            };

            if key.package_identity() != dependency.package() {
                return Err(broken_declaration_rule(Rule::DependencyKeyPackageMismatch, None));
            }

            Ok(key.kind())
        }
        InterfaceSymbolReference::CompilerKnown(reference) => Ok(reference.kind()),
    }
}

/// Returns the surface entry of a local symbol.
fn local_symbol_entry(
    id: bray_symbols::InterfaceSymbolId,
    surface: &PackageInterfaceSurface,
) -> Result<&bray_symbols::ImportedSymbolIdentity, InterfaceValidationError> {
    let symbols = surface.symbols();

    symbols
        .symbol(id)
        .ok_or_else(|| missing_slot(crate::InterfaceValidationField::Declaration, id.raw(), symbols.symbols().len()))
}

const fn unsupported_reference_shape() -> InterfaceValidationError {
    unsupported(crate::InterfaceValidationField::SymbolReferenceShape)
}

pub(in crate::semantic::validation) fn validate_index(
    field: Field,
    raw: u32,
    length: usize,
) -> Result<(), InterfaceValidationError> {
    super::super::checked_index(field, raw, length).map(|_| ())
}

pub(in crate::semantic::validation) fn reference_has_owner(
    reference: &InterfaceSymbolReference,
    owner: &InterfaceSymbolReference,
    surface: &PackageInterfaceSurface,
) -> Result<bool, InterfaceValidationError> {
    match (reference, owner) {
        (InterfaceSymbolReference::CompilerKnown(reference), InterfaceSymbolReference::CompilerKnown(owner)) => {
            let matches = match (reference.key().data(), owner.key().data()) {
                (bray_symbols::SymbolKeyData::Synthesized(child), _) => child.subject() == owner.key(),
                (
                    bray_symbols::SymbolKeyData::CompilerKnownDeclaration { key, .. },
                    bray_symbols::SymbolKeyData::CompilerKnownDeclaration { key: parent, .. },
                ) => {
                    let catalog = &bray_compiler_known::COMPILER_KNOWN_CATALOG;

                    catalog
                        .compiler_known_declaration_by_key(key)
                        .and_then(|child| match child.owner() {
                            bray_compiler_known::CompilerKnownDeclarationOwner::Declaration(owner) => {
                                catalog.compiler_known_declaration(owner)
                            }
                            _ => None,
                        })
                        .is_some_and(|owner| owner.key() == parent)
                }
                _ => false,
            };

            Ok(matches)
        }
        (InterfaceSymbolReference::CompilerKnown(_), _) | (_, InterfaceSymbolReference::CompilerKnown(_)) => Ok(false),
        _ => Ok(reference_key(reference, surface)?.owner() == Some(reference_key(owner, surface)?)),
    }
}
