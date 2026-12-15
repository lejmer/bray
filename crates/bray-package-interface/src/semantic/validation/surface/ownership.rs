use std::collections::BTreeMap;

use bray_diagnostics::{DiagnosticInterfaceSemanticRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};
use bray_symbols::DeclaredStorageShape;

use crate::semantic::codec::broken_rule;
use crate::{
    InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantTermId, InterfaceConstantValueKind,
    InterfaceGenericArgument, InterfaceSemantics, InterfaceSymbolReference, InterfaceType, InterfaceTypeId,
    InterfaceValidationError, PackageInterfaceSurface,
};

type Bindings = BTreeMap<InterfaceSymbolReference, InterfaceGenericArgument>;

/// Counts one step of following execution condition terms and stops at the fixed work limit.
fn spend_work(remaining: &mut usize, term: Option<InterfaceConstantTermId>) -> Result<(), InterfaceValidationError> {
    *remaining = remaining.checked_sub(1).ok_or_else(|| {
        broken_rule(
            Rule::ExecutionConditionWorkExceeded,
            term.map(|term| Subject::ConstantTerm(term.raw())),
        )
    })?;

    Ok(())
}

impl InterfaceSemantics {
    pub(in crate::semantic::validation) fn validate_owned_preservation(
        &self,
        transfer: &bray_symbols::DependencyOwnedTransfer<InterfaceConstantProjection, InterfaceConstantTermId>,
        inputs: &[InterfaceTypeId],
        surface: &PackageInterfaceSurface,
    ) -> Result<(), InterfaceValidationError> {
        if transfer.preservation().children().is_empty() {
            return Ok(());
        }

        let mut term = transfer.input();
        let mut projections = Vec::new();
        let mut remaining = bray_symbols::EXECUTION_CONDITION_WORK_LIMIT;

        let ty = loop {
            spend_work(&mut remaining, Some(transfer.input()))?;

            match self.constant_term_at(term)? {
                InterfaceConstantTerm::CallableArgument(ordinal) => {
                    break *usize::try_from(ordinal.raw())
                        .ok()
                        .and_then(|index| inputs.get(index))
                        .ok_or_else(|| {
                            broken_rule(Rule::PreservationInputOutOfRange, Some(Subject::Parameter(ordinal.raw())))
                        })?;
                }
                InterfaceConstantTerm::Projection(projection) => {
                    projections.push(projection.kind());
                    term = projection.subject();
                }
                _ => {
                    return Err(broken_rule(
                        Rule::PreservationInputShape,
                        Some(Subject::ConstantTerm(term.raw())),
                    ));
                }
            }
        };

        let mut bindings = Bindings::new();
        let mut ty = Some(ty);

        for projection in projections.into_iter().rev() {
            ty = self.preservation_projection_type(ty, &projection, &mut bindings, surface, true)?;
        }

        let mut pending = vec![(transfer.preservation(), ty, bindings)];

        while let Some((mask, ty, bindings)) = pending.pop() {
            spend_work(&mut remaining, Some(transfer.input()))?;

            for (projection, child) in mask.children() {
                let mut bindings = bindings.clone();
                let ty = self.preservation_projection_type(ty, projection, &mut bindings, surface, false)?;

                pending.push((child, ty, bindings));
            }
        }

        Ok(())
    }

    /// Returns the type that a preservation projection selects, or `None` below a field of another package's type,
    /// whose field types this interface doesn't carry.
    fn preservation_projection_type(
        &self,
        ty: Option<InterfaceTypeId>,
        projection: &InterfaceConstantProjection,
        bindings: &mut Bindings,
        surface: &PackageInterfaceSurface,
        input_projection: bool,
    ) -> Result<Option<InterfaceTypeId>, InterfaceValidationError> {
        let Some(mut ty) = ty else {
            super::execution::validate_projection(projection, surface)?;

            return Ok(None);
        };

        let mut remaining = bray_symbols::EXECUTION_CONDITION_WORK_LIMIT;

        let shape = loop {
            spend_work(&mut remaining, None)?;

            let shape = self.type_at(ty)?;

            match shape {
                InterfaceType::Borrow { target, .. } if input_projection => ty = *target,
                InterfaceType::TypeParameter(parameter) => {
                    let Some(InterfaceGenericArgument::Type(target)) = bindings.get(parameter) else {
                        return Err(broken_rule(
                            Rule::PreservationTypeParameterUnbound,
                            Some(Subject::Type(ty.raw())),
                        ));
                    };

                    ty = *target;
                }
                InterfaceType::ContextualSelf(context)
                    if super::reference::validate_symbol_kind(context, surface)?.is_implementation() =>
                {
                    ty = self
                        .implementations
                        .iter()
                        .find(|implementation| &implementation.implementation == context)
                        .map(|implementation| implementation.subject)
                        .ok_or_else(|| {
                            broken_rule(Rule::PreservationSelfImplementationMissing, Some(Subject::Type(ty.raw())))
                        })?;
                }
                _ => break shape,
            }
        };

        match (shape, projection) {
            (InterfaceType::Tuple(elements), InterfaceConstantProjection::TupleElement(ordinal)) => {
                usize::try_from(ordinal.raw())
                    .ok()
                    .and_then(|index| elements.get(index))
                    .copied()
                    .map(Some)
                    .ok_or_else(|| broken_rule(Rule::PreservationTupleElementOutOfRange, Some(Subject::Type(ty.raw()))))
            }
            (InterfaceType::Nullable(target), InterfaceConstantProjection::NullableValue) => Ok(Some(*target)),
            (InterfaceType::Array { element, length }, InterfaceConstantProjection::ArrayElementOrdinal(ordinal)) => {
                // Generic bounds can remain symbolic in a valid exported body.
                // A mask selects existing inline data and grants no access authority.
                if self
                    .preservation_array_length(*length, bindings)?
                    .is_some_and(|length| u64::from(ordinal.raw()) >= length)
                {
                    return Err(broken_rule(
                        Rule::PreservationArrayElementOutOfRange,
                        Some(Subject::Type(ty.raw())),
                    ));
                }

                Ok(Some(*element))
            }
            (
                InterfaceType::Named { definition, substitution },
                InterfaceConstantProjection::ProductField(_) | InterfaceConstantProjection::UnionPayloadField { .. },
            ) => {
                self.preservation_named_projection_type(definition, Some(*substitution), projection, bindings, surface)
            }
            (
                InterfaceType::ContextualSelf(definition),
                InterfaceConstantProjection::ProductField(_) | InterfaceConstantProjection::UnionPayloadField { .. },
            ) if matches!(
                super::reference::validate_symbol_kind(definition, surface)?,
                bray_symbols::SymbolKind::Struct | bray_symbols::SymbolKind::Union
            ) =>
            {
                self.preservation_named_projection_type(definition, None, projection, bindings, surface)
            }
            _ => Err(broken_rule(Rule::PreservationProjectionMismatch, Some(Subject::Type(ty.raw())))),
        }
    }

    fn preservation_named_projection_type(
        &self,
        definition: &InterfaceSymbolReference,
        substitution: Option<crate::InterfaceGenericSubstitutionId>,
        projection: &InterfaceConstantProjection,
        bindings: &mut Bindings,
        surface: &PackageInterfaceSurface,
    ) -> Result<Option<InterfaceTypeId>, InterfaceValidationError> {
        super::execution::validate_projection(projection, surface)?;

        let subject = crate::semantic::validation::lookup::declaration_subject(definition);

        if !matches!(definition, InterfaceSymbolReference::Local(_)) {
            let owned = match projection {
                InterfaceConstantProjection::ProductField(field) => {
                    super::reference_has_owner(field, definition, surface)?
                }
                InterfaceConstantProjection::UnionPayloadField { variant, .. } => {
                    super::reference_has_owner(variant, definition, surface)?
                }
                _ => false,
            };

            return owned
                .then_some(None)
                .ok_or_else(|| broken_rule(Rule::PreservationFieldMissing, subject));
        }

        let representation = self
            .type_representations
            .iter()
            .find(|representation| representation.subject() == *definition)
            .ok_or_else(|| broken_rule(Rule::PreservationRepresentationMissing, subject))?;

        let ty = match (representation.storage(), projection) {
            (DeclaredStorageShape::Structure(members), InterfaceConstantProjection::ProductField(field)) => members
                .iter()
                .find(|member| member.field().as_ref() == Some(field))
                .map(|member| *member.ty()),
            (DeclaredStorageShape::Union(variants), InterfaceConstantProjection::UnionPayloadField { field, .. }) => {
                variants
                    .iter()
                    .flat_map(|variant| variant.members())
                    .find(|member| member.field().as_ref() == Some(field))
                    .map(|member| *member.ty())
            }
            _ => None,
        }
        .ok_or_else(|| broken_rule(Rule::PreservationFieldMissing, subject))?;

        if let Some(substitution) = substitution {
            let substitution = self.substitution_at(substitution)?;

            for binding in substitution.bindings() {
                let argument = match binding.argument() {
                    // Only an argument that names a bound parameter is rebound. Others pass through unchanged.
                    InterfaceGenericArgument::Type(target) => {
                        match target.to_index().and_then(|index| self.types.get(index)) {
                            Some(InterfaceType::TypeParameter(parameter)) => {
                                bindings.get(parameter).cloned().unwrap_or(binding.argument())
                            }
                            _ => binding.argument(),
                        }
                    }
                    InterfaceGenericArgument::Constant(term) => {
                        match term.to_index().and_then(|index| self.constant_terms.get(index)) {
                            Some(InterfaceConstantTerm::Parameter(parameter)) => {
                                bindings.get(parameter).cloned().unwrap_or(binding.argument())
                            }
                            _ => binding.argument(),
                        }
                    }
                };

                bindings.insert(binding.parameter(), argument);
            }
        }

        Ok(Some(ty))
    }

    fn preservation_array_length(
        &self,
        length: InterfaceConstantTermId,
        bindings: &Bindings,
    ) -> Result<Option<u64>, InterfaceValidationError> {
        let subject = Some(Subject::ConstantTerm(length.raw()));
        let mut term = length;

        for _ in 0..bray_symbols::EXECUTION_CONDITION_WORK_LIMIT {
            match self.constant_term_at(term)? {
                InterfaceConstantTerm::Typed { term: inner, .. } => term = *inner,
                InterfaceConstantTerm::Parameter(parameter) => match bindings.get(parameter) {
                    Some(InterfaceGenericArgument::Constant(value)) => term = *value,
                    None => return Ok(None),
                    Some(InterfaceGenericArgument::Type(_)) => {
                        return Err(broken_rule(Rule::PreservationLengthArgumentKind, subject));
                    }
                },
                InterfaceConstantTerm::IntegerLiteral { value, .. } => {
                    return value
                        .to_u64()
                        .map(Some)
                        .ok_or_else(|| broken_rule(Rule::PreservationLengthRange, subject));
                }
                InterfaceConstantTerm::Value(value) => {
                    return match self.constant_value_at(*value)?.kind() {
                        InterfaceConstantValueKind::Integer(value) => value
                            .to_u64()
                            .map(Some)
                            .ok_or_else(|| broken_rule(Rule::PreservationLengthRange, subject)),
                        _ => Err(broken_rule(Rule::PreservationLengthKind, subject)),
                    };
                }
                _ => return Ok(None),
            }
        }

        Err(broken_rule(Rule::ExecutionConditionWorkExceeded, subject))
    }
}

#[cfg(test)]
mod tests {
    use bray_diagnostics::{DiagnosticInterfaceSemanticRule as Rule, DiagnosticInterfaceSemanticSubject as Subject};

    fn broken(rule: Rule, subject: Subject) -> Result<(), crate::InterfaceValidationError> {
        Err(crate::semantic::codec::broken_rule(rule, Some(subject)))
    }

    use crate::{
        InterfaceConstantProjection, InterfaceConstantTerm, InterfaceConstantTermId, InterfaceSemantics,
        InterfaceSymbolReference, InterfaceType, InterfaceTypeId,
    };
    use bray_symbols::{
        DeclaredStorageShape, DependencyOwnedTransfer, DependencyValuePreservation as Mask, SymbolOrdinal,
    };

    #[test]
    fn masks_select_the_owned_input_projection_and_cannot_follow_borrows() {
        let bundle = crate::test_support::package_interface_export_bundle();
        let empty = InterfaceTypeId::new(0);
        let nullable = InterfaceTypeId::new(1);
        let tuple = InterfaceTypeId::new(2);
        let borrowed = InterfaceTypeId::new(3);
        let input = InterfaceConstantTermId::new(0);
        let selected = InterfaceConstantTermId::new(1);
        let field = InterfaceConstantProjection::TupleElement(SymbolOrdinal::new(0));

        let semantics = InterfaceSemantics::new().with_values(
            [],
            [
                InterfaceType::Tuple([].into()),
                InterfaceType::Nullable(empty),
                InterfaceType::Tuple([nullable].into()),
                InterfaceType::Borrow {
                    kind: bray_symbols::BorrowKind::Mutable,
                    target: tuple,
                },
            ],
            [],
            [
                InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(0)),
                InterfaceConstantTerm::Projection(bray_symbols::ConstantProjection::new(input, field.clone())),
            ],
        );

        let transfer = DependencyOwnedTransfer::new(selected, []).with_preservation(Mask::new(
            true,
            [(InterfaceConstantProjection::NullableValue, Mask::none())].into(),
        ));

        assert!(
            semantics
                .validate_owned_preservation(&transfer, &[borrowed], bundle.surface())
                .is_ok()
        );

        let malformed = transfer
            .clone()
            .with_preservation(Mask::new(true, [(field.clone(), Mask::none())].into()));

        assert_eq!(
            semantics.validate_owned_preservation(&malformed, &[borrowed], bundle.surface()),
            broken(Rule::PreservationProjectionMismatch, Subject::Type(1))
        );

        let reached =
            DependencyOwnedTransfer::new(input, []).with_preservation(Mask::new(true, [(field, Mask::none())].into()));

        assert_eq!(
            semantics.validate_owned_preservation(&reached, &[borrowed], bundle.surface()),
            broken(Rule::PreservationProjectionMismatch, Subject::Type(3))
        );
    }

    #[test]
    fn masks_resolve_named_and_contextual_self_owners() {
        use crate::{
            InterfaceGenericSubstitution, InterfaceGenericSubstitutionId, InterfaceImplementationRecord,
            InterfaceProductIdentity, InterfaceTypeRepresentation,
        };

        use bray_symbols::{PackageIdentity, SymbolKind};

        let package = PackageIdentity::try_new("example.preservation").expect("fixture package is valid");
        let module = crate::test_support::module_key(package.clone(), "api");
        let first = crate::test_support::named_key(module.clone(), SymbolKind::Struct, "First");
        let second = crate::test_support::named_key(module.clone(), SymbolKind::Struct, "Second");

        let implementation =
            crate::test_support::named_key(module.clone(), SymbolKind::InherentImplementation, "FirstImpl");

        let trait_key = crate::test_support::named_key(module, SymbolKind::Trait, "Unrelated");
        let first_field = crate::test_support::named_key(first.clone(), SymbolKind::StructField, "value");
        let second_field = crate::test_support::named_key(second.clone(), SymbolKind::StructField, "value");

        let surface = crate::test_support::identity_surface(
            package,
            InterfaceProductIdentity::try_new("library").expect("fixture product is valid"),
            [
                first.clone(),
                second.clone(),
                implementation.clone(),
                trait_key.clone(),
                first_field.clone(),
                second_field.clone(),
            ],
            [],
        );

        let reference = |key| {
            InterfaceSymbolReference::Local(surface.symbol_by_external_key(key).expect("fixture symbol is exported"))
        };

        let first = reference(&first);
        let first_field = reference(&first_field);
        let second_field = reference(&second_field);
        let implementation = reference(&implementation);
        let trait_key = reference(&trait_key);
        let scalar = InterfaceTypeId::new(0);
        let owner = InterfaceTypeId::new(1);
        let input = InterfaceConstantTermId::new(0);

        let semantics = InterfaceSemantics {
            substitutions: [InterfaceGenericSubstitution::new(first.clone(), [])].into(),
            types: [
                InterfaceType::Tuple([].into()),
                InterfaceType::Named {
                    definition: first.clone(),
                    substitution: InterfaceGenericSubstitutionId::new(0),
                },
                InterfaceType::ContextualSelf(first.clone()),
                InterfaceType::ContextualSelf(implementation.clone()),
                InterfaceType::ContextualSelf(trait_key),
            ]
            .into(),
            constant_terms: [InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(
                0,
            ))]
            .into(),
            type_representations: [InterfaceTypeRepresentation::with_storage(
                first,
                DeclaredStorageShape::Structure(
                    [bray_symbols::DeclaredStructStorageMember::new(
                        Some(first_field.clone()),
                        scalar,
                    )]
                    .into(),
                ),
            )]
            .into(),
            implementations: [InterfaceImplementationRecord::new(
                implementation,
                owner,
                None,
            )]
            .into(),
            ..InterfaceSemantics::default()
        };

        for (field, valid) in [(first_field, true), (second_field, false)] {
            let transfer = DependencyOwnedTransfer::new(input, []).with_preservation(Mask::new(
                true,
                [(InterfaceConstantProjection::ProductField(field), Mask::none())].into(),
            ));

            let expected = if valid {
                Ok(())
            } else {
                broken(Rule::PreservationFieldMissing, Subject::Declaration(2))
            };

            for ty in [owner, InterfaceTypeId::new(2), InterfaceTypeId::new(3)] {
                assert_eq!(semantics.validate_owned_preservation(&transfer, &[ty], &surface), expected);
            }

            assert_eq!(
                semantics.validate_owned_preservation(&transfer, &[InterfaceTypeId::new(4)], &surface),
                broken(Rule::PreservationProjectionMismatch, Subject::Type(4))
            );
        }
    }

    #[test]
    fn masks_follow_fields_of_types_from_other_packages_that_declare_them() {
        use bray_compiler_known::CompilerKnownDeclarationKey;
        use bray_symbols::{SymbolKey, SymbolKind};

        let compiler_known = |name: &'static str, kind| {
            let key = CompilerKnownDeclarationKey::try_new(name)
                .and_then(|key| SymbolKey::compiler_known_declaration(key, kind))
                .unwrap_or_else(|| panic!("compiler-known {name} key must be valid"));

            InterfaceSymbolReference::CompilerKnown(
                crate::CompilerKnownSymbolReference::try_new(key)
                    .unwrap_or_else(|error| panic!("compiler-known {name} reference must be valid: {error:?}")),
            )
        };

        let bundle = crate::test_support::package_interface_export_bundle();
        let owner = compiler_known("OwnedPointer", SymbolKind::Struct);
        let input = InterfaceConstantTermId::new(0);

        let semantics = InterfaceSemantics {
            substitutions: [crate::InterfaceGenericSubstitution::new(owner.clone(), [])].into(),
            types: [InterfaceType::Named {
                definition: owner,
                substitution: crate::InterfaceGenericSubstitutionId::new(0),
            }]
            .into(),
            constant_terms: [InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(
                0,
            ))]
            .into(),
            ..InterfaceSemantics::default()
        };

        for (field, valid) in [
            ("OwnedPointerAddress", true),
            ("SharedPointerAddress", false),
        ] {
            let field = compiler_known(field, SymbolKind::StructField);

            let transfer = DependencyOwnedTransfer::new(input, []).with_preservation(Mask::new(
                true,
                [(InterfaceConstantProjection::ProductField(field), Mask::none())].into(),
            ));

            let expected = if valid {
                Ok(())
            } else {
                Err(crate::semantic::codec::broken_rule(Rule::PreservationFieldMissing, None))
            };

            assert_eq!(
                semantics.validate_owned_preservation(&transfer, &[InterfaceTypeId::new(0)], bundle.surface()),
                expected
            );
        }
    }

    #[test]
    fn array_masks_allow_symbolic_lengths_and_reject_known_out_of_bounds() {
        use crate::InterfaceProductIdentity;
        use bray_symbols::{IntegerConstant, PackageIdentity, SymbolKind, TargetSizedIntegerType};

        let package = PackageIdentity::try_new("example.arraypreservation").expect("fixture package is valid");
        let module = crate::test_support::module_key(package.clone(), "api");
        let owner = crate::test_support::named_key(module, SymbolKind::Struct, "Owner");
        let parameter = crate::test_support::named_key(owner.clone(), SymbolKind::GenericConstParameter, "N");

        let surface = crate::test_support::identity_surface(
            package,
            InterfaceProductIdentity::try_new("library").expect("fixture product is valid"),
            [owner, parameter.clone()],
            [],
        );

        let parameter = InterfaceSymbolReference::Local(
            surface.symbol_by_external_key(&parameter).expect("fixture symbol is exported"),
        );

        let input = InterfaceConstantTermId::new(0);
        let symbolic = InterfaceTypeId::new(1);
        let fixed = InterfaceTypeId::new(2);

        let semantics = InterfaceSemantics::new().with_values(
            [],
            [
                InterfaceType::Tuple([].into()),
                InterfaceType::Array {
                    element: InterfaceTypeId::new(0),
                    length: InterfaceConstantTermId::new(1),
                },
                InterfaceType::Array {
                    element: InterfaceTypeId::new(0),
                    length: InterfaceConstantTermId::new(2),
                },
            ],
            [],
            [
                InterfaceConstantTerm::CallableArgument(SymbolOrdinal::new(0)),
                InterfaceConstantTerm::Parameter(parameter),
                InterfaceConstantTerm::IntegerLiteral {
                    ty: TargetSizedIntegerType::Usize,
                    value: IntegerConstant::from_u64(1),
                },
            ],
        );

        for (ty, index, valid) in [(symbolic, 0, true), (fixed, 0, true), (fixed, 1, false)] {
            let transfer = DependencyOwnedTransfer::new(input, []).with_preservation(Mask::new(
                true,
                [(
                    InterfaceConstantProjection::ArrayElementOrdinal(SymbolOrdinal::new(index)),
                    Mask::none(),
                )]
                .into(),
            ));

            let expected = if valid {
                Ok(())
            } else {
                broken(Rule::PreservationArrayElementOutOfRange, Subject::Type(2))
            };

            assert_eq!(semantics.validate_owned_preservation(&transfer, &[ty], &surface), expected);
        }
    }
}
