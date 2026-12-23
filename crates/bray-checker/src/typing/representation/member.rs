use std::collections::BTreeSet;

use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticStoredTypeProblem;
use bray_source::SourceSpan;
use bray_symbols::{
    AvailableCompilerKnownSymbols, DeclaredCopyContract, DeclaredStorageShape, DeclaredStructStorageMember,
    DeclaredTypeRepresentation, DeclaredUnionStorageMember, DeclaredUnionStorageVariant, GenericTypeParameterSymbolId,
    NamedTypeSymbolId,
};

use super::model::{DeclaredStorageMemberIdentity, DeclaredTypeDefinition};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Copyability {
    Always,
    Conditional,
    Never,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct MemberRepresentation {
    pub(super) finite: bool,
    pub(super) plain: bool,
    pub(super) c_compatible: bool,
    pub(super) flexible: bool,
    pub(super) copyable: Copyability,
    pub(super) copy_dependencies: BTreeSet<GenericTypeParameterSymbolId>,
    pub(super) non_copyable_members: BTreeSet<SourceSpan>,
    pub(super) stored_type_problems: BTreeSet<DiagnosticStoredTypeProblem>,
    pub(super) recursive_cycles: Vec<RepresentationCycle>,
    pub(super) recovered: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct RepresentationCycle {
    pub(super) root: NamedTypeSymbolId,
    pub(super) locations: Vec<SourceSpan>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ActiveRepresentation {
    pub(super) subject: NamedTypeSymbolId,
    pub(super) declaration: SourceSpan,
    pub(super) incoming_member: Option<SourceSpan>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CheckedRepresentation {
    pub(super) representation: DeclaredTypeRepresentation,
    pub(super) recursive_cycles: Vec<RepresentationCycle>,
}

impl MemberRepresentation {
    pub(super) const SCALAR: Self = Self {
        finite: true,
        plain: true,
        c_compatible: true,
        flexible: false,
        copyable: Copyability::Always,
        copy_dependencies: BTreeSet::new(),
        non_copyable_members: BTreeSet::new(),
        stored_type_problems: BTreeSet::new(),
        recursive_cycles: Vec::new(),
        recovered: false,
    };

    pub(super) fn invalid(problem: DiagnosticStoredTypeProblem) -> Self {
        Self {
            finite: false,
            plain: false,
            c_compatible: false,
            flexible: false,
            copyable: Copyability::Never,
            copy_dependencies: BTreeSet::new(),
            non_copyable_members: BTreeSet::new(),
            stored_type_problems: BTreeSet::from([problem]),
            recursive_cycles: Vec::new(),
            recovered: false,
        }
    }

    pub(super) const fn recovered_invalid() -> Self {
        Self {
            finite: false,
            plain: false,
            c_compatible: false,
            flexible: false,
            copyable: Copyability::Never,
            copy_dependencies: BTreeSet::new(),
            non_copyable_members: BTreeSet::new(),
            stored_type_problems: BTreeSet::new(),
            recursive_cycles: Vec::new(),
            recovered: true,
        }
    }

    pub(super) fn aggregate(values: impl IntoIterator<Item = Self>) -> Self {
        values.into_iter().fold(Self::SCALAR, |mut result, value| {
            result.finite &= value.finite;
            result.plain &= value.plain;
            result.c_compatible &= value.c_compatible;
            result.flexible |= value.flexible;
            result.copyable = combine_copyability(result.copyable, value.copyable);
            result.copy_dependencies.extend(value.copy_dependencies);

            result.non_copyable_members.extend(value.non_copyable_members);

            result.stored_type_problems.extend(value.stored_type_problems);

            for cycle in value.recursive_cycles {
                if !result.recursive_cycles.contains(&cycle) {
                    result.recursive_cycles.push(cycle);
                }
            }

            result.recovered |= value.recovered;

            result
        })
    }
}

fn combine_copyability(left: Copyability, right: Copyability) -> Copyability {
    match (left, right) {
        (Copyability::Never, _) | (_, Copyability::Never) => Copyability::Never,
        (Copyability::Conditional, _) | (_, Copyability::Conditional) => Copyability::Conditional,
        (Copyability::Always, Copyability::Always) => Copyability::Always,
    }
}

pub(super) fn canonical_cycle(
    active: &[ActiveRepresentation],
    closing_member: Option<SourceSpan>,
) -> RepresentationCycle {
    let root_index = active
        .iter()
        .enumerate()
        .min_by_key(|(_, entry)| entry.subject)
        .map_or(0, |(index, _)| index);

    let mut locations = Vec::with_capacity(active.len().saturating_mul(2));

    for offset in 0..active.len() {
        let index = (root_index + offset) % active.len();
        let next_index = (index + 1) % active.len();

        push_distinct_location(&mut locations, active[index].declaration);

        let edge = if next_index == 0 {
            closing_member
        } else {
            active[next_index].incoming_member
        };

        if let Some(edge) = edge {
            push_distinct_location(&mut locations, edge);
        }
    }

    RepresentationCycle { root: active[root_index].subject, locations }
}

fn push_distinct_location(locations: &mut Vec<SourceSpan>, location: SourceSpan) {
    if !locations.contains(&location) {
        locations.push(location);
    }
}

pub(super) fn storage_shape(definition: &DeclaredTypeDefinition) -> DeclaredStorageShape {
    match definition.subject() {
        NamedTypeSymbolId::Struct(_) => DeclaredStorageShape::Structure(
            definition
                .fields()
                .iter()
                .filter_map(|member| match member.identity() {
                    DeclaredStorageMemberIdentity::StructField(field) => {
                        Some(DeclaredStructStorageMember::new(Some(field), member.ty().clone()))
                    }
                    DeclaredStorageMemberIdentity::UnionPayloadField(_) => None,
                })
                .collect(),
        ),
        NamedTypeSymbolId::Union(_) => DeclaredStorageShape::Union(
            definition
                .variants()
                .iter()
                .map(|variant| {
                    let members = variant.payload().iter().filter_map(|member| match member.identity() {
                        DeclaredStorageMemberIdentity::UnionPayloadField(field) => {
                            Some(DeclaredUnionStorageMember::new(Some(field), member.ty().clone()))
                        }
                        DeclaredStorageMemberIdentity::StructField(_) => None,
                    });

                    DeclaredUnionStorageVariant::new(variant.id(), members)
                })
                .collect(),
        ),
    }
}

pub(super) fn member_representation(checked: &CheckedRepresentation) -> MemberRepresentation {
    let representation = &checked.representation;

    MemberRepresentation {
        finite: representation.has_finite_size(),
        plain: representation.is_plain_storage(),
        c_compatible: matches!(
            representation.layout(),
            bray_symbols::DeclaredLayoutMode::C | bray_symbols::DeclaredLayoutMode::Transparent
        ),
        flexible: false,
        copyable: match representation.copy_contract() {
            DeclaredCopyContract::Absent => Copyability::Never,
            DeclaredCopyContract::Unconditional => Copyability::Always,
            DeclaredCopyContract::Conditional => Copyability::Conditional,
        },
        copy_dependencies: representation.copy_dependencies().iter().copied().collect(),
        non_copyable_members: BTreeSet::new(),
        stored_type_problems: BTreeSet::new(),
        recursive_cycles: checked.recursive_cycles.clone(),
        recovered: representation.is_recovered(),
    }
}

pub(super) fn apply_copy_dependencies(
    checked: CheckedRepresentation,
    dependencies: MemberRepresentation,
) -> MemberRepresentation {
    let representation = &checked.representation;
    let mut recursive_cycles = checked.recursive_cycles;

    for cycle in dependencies.recursive_cycles {
        if !recursive_cycles.contains(&cycle) {
            recursive_cycles.push(cycle);
        }
    }

    MemberRepresentation {
        finite: representation.has_finite_size(),
        plain: representation.is_plain_storage(),
        c_compatible: matches!(
            representation.layout(),
            bray_symbols::DeclaredLayoutMode::C | bray_symbols::DeclaredLayoutMode::Transparent
        ),
        flexible: false,
        copyable: match representation.copy_contract() {
            DeclaredCopyContract::Absent => Copyability::Never,
            DeclaredCopyContract::Unconditional => Copyability::Always,
            DeclaredCopyContract::Conditional => dependencies.copyable,
        },
        copy_dependencies: dependencies.copy_dependencies,
        non_copyable_members: dependencies.non_copyable_members,
        stored_type_problems: dependencies.stored_type_problems,
        recursive_cycles,
        recovered: representation.is_recovered() || dependencies.recovered,
    }
}

pub(super) fn uninit_representation(mut element: MemberRepresentation) -> MemberRepresentation {
    element.plain = false;
    element.copyable = Copyability::Never;
    element.copy_dependencies.clear();
    element.non_copyable_members.clear();

    element
}

pub(super) fn named_representation_role(
    symbols: &AvailableCompilerKnownSymbols,
    definition: NamedTypeSymbolId,
) -> Option<RepresentationRole> {
    match definition {
        NamedTypeSymbolId::Struct(definition) => symbols.symbol_representation(definition),
        NamedTypeSymbolId::Union(definition) => symbols.symbol_representation(definition),
    }
}

pub(super) fn compiler_known_representation(role: RepresentationRole) -> MemberRepresentation {
    if role.numeric_kind().is_some()
        || matches!(
            role,
            RepresentationRole::ScalarBool
                | RepresentationRole::ScalarChar
                | RepresentationRole::Unit
                | RepresentationRole::Never
        )
    {
        return MemberRepresentation::SCALAR;
    }

    match role {
        RepresentationRole::String
        | RepresentationRole::Range
        | RepresentationRole::RawPointer
        | RepresentationRole::FunctionPointer
        | RepresentationRole::DevicePointer => MemberRepresentation {
            finite: true,
            plain: false,
            c_compatible: false,
            flexible: false,
            copyable: Copyability::Always,
            copy_dependencies: BTreeSet::new(),
            non_copyable_members: BTreeSet::new(),
            stored_type_problems: BTreeSet::new(),
            recursive_cycles: Vec::new(),
            recovered: false,
        },
        RepresentationRole::Atomic
        | RepresentationRole::Future
        | RepresentationRole::Uninit
        | RepresentationRole::Task
        | RepresentationRole::PanicReport => MemberRepresentation {
            finite: true,
            plain: false,
            c_compatible: false,
            flexible: false,
            copyable: Copyability::Never,
            copy_dependencies: BTreeSet::new(),
            non_copyable_members: BTreeSet::new(),
            stored_type_problems: BTreeSet::new(),
            recursive_cycles: Vec::new(),
            recovered: false,
        },
        RepresentationRole::Result | RepresentationRole::RunResult | RepresentationRole::ConversionError => {
            MemberRepresentation {
                finite: true,
                plain: false,
                c_compatible: false,
                flexible: false,
                copyable: Copyability::Conditional,
                copy_dependencies: BTreeSet::new(),
                non_copyable_members: BTreeSet::new(),
                stored_type_problems: BTreeSet::new(),
                recursive_cycles: Vec::new(),
                recovered: false,
            }
        }
        RepresentationRole::BooleanTrue
        | RepresentationRole::BooleanFalse
        | RepresentationRole::UnitValue
        | RepresentationRole::NoneValue => MemberRepresentation::recovered_invalid(),
        _ => MemberRepresentation::recovered_invalid(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use bray_diagnostics::DiagnosticStoredTypeProblem;

    use super::{Copyability, MemberRepresentation, uninit_representation};

    #[test]
    fn uninit_preserves_element_storage_constraints() {
        let result = uninit_representation(MemberRepresentation::invalid(DiagnosticStoredTypeProblem::Slice));

        assert!(!result.finite);
        assert!(!result.plain);
        assert_eq!(result.copyable, Copyability::Never);

        assert_eq!(
            result.stored_type_problems,
            BTreeSet::from([DiagnosticStoredTypeProblem::Slice])
        );
    }

    #[test]
    fn uninit_is_not_plain_or_copyable() {
        let result = uninit_representation(MemberRepresentation::SCALAR);

        assert!(result.finite);
        assert!(!result.plain);
        assert_eq!(result.copyable, Copyability::Never);
    }
}
