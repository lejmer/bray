use bray_binder::SymbolQueryProvider;
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    DeclaredLayoutMode, GenericArgument, NamedTypeSymbolId, StructFieldTypeQuery, SymbolQueryRequest, TypeData,
    TypeExpressionTemplate, TypeId,
};

use super::super::super::Compilation;
use super::abi::compiler_known_representation;
use crate::compilation::{ForeignDataKind, ForeignQueryContext, ForeignQueryFailure};
use crate::fact::{CancellationToken, FactQueryError};

pub(super) fn resolve_template_type(
    compilation: &Compilation,
    template: &TypeExpressionTemplate,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<TypeId>, FactQueryError> {
    let constants = compilation.checked_constant_terms_for_templates_with_cancellation([template], cancellation)?;

    diagnostics.extend(constants.diagnostics().iter().cloned());

    Ok(bray_checker::resolve_type_expression_template(
        compilation.semantic_value_store()?,
        template,
        constants.value(),
    ))
}

pub(super) fn type_has_representation(
    compilation: &Compilation,
    ty: TypeId,
    expected: RepresentationRole,
) -> Result<bool, FactQueryError> {
    let values = compilation.semantic_value_store()?;

    let data = values.type_data(ty);

    let TypeData::Named { definition, .. } = data else {
        return Ok(false);
    };

    Ok(compiler_known_representation(compilation, *definition) == Some(expected))
}

pub(super) fn raw_pointer_targets(
    compilation: &Compilation,
    ty: TypeId,
    expected_target: RepresentationRole,
) -> Result<bool, FactQueryError> {
    let Some(target) = raw_pointer_target(compilation, ty)? else {
        return Ok(false);
    };

    type_has_representation(compilation, target, expected_target)
}

pub(super) fn raw_pointer_target(compilation: &Compilation, ty: TypeId) -> Result<Option<TypeId>, FactQueryError> {
    let values = compilation.semantic_value_store()?;

    let data = values.type_data(ty);

    let TypeData::Named { definition, substitution } = data else {
        return Ok(None);
    };

    if compiler_known_representation(compilation, *definition) != Some(RepresentationRole::RawPointer) {
        return Ok(None);
    }

    let substitution = values.generic_substitution_data(*substitution);

    let [binding] = substitution.bindings() else {
        return Ok(None);
    };

    let GenericArgument::Type(target) = binding.argument() else {
        return Ok(None);
    };

    Ok(Some(target))
}

#[derive(Clone, Copy)]
pub(in crate::compilation) enum AbiField {
    NativePointer,
    Scalar(RepresentationRole),
    Array {
        element: RepresentationRole,
        length: u64,
    },
    Pointer(RepresentationRole),
    Struct(&'static [AbiField]),
    PointerStruct(&'static [AbiField]),
}

pub(in crate::compilation) fn c_struct_matches(
    compilation: &Compilation,
    ty: TypeId,
    expected_fields: &[AbiField],
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, FactQueryError> {
    let values = compilation.semantic_value_store()?;

    let data = values.type_data(ty);

    let TypeData::Named {
        definition: NamedTypeSymbolId::Struct(structure),
        substitution,
    } = data
    else {
        return Ok(false);
    };

    let representation =
        compilation.declared_type_representation_with_cancellation((*structure).into(), cancellation)?;

    diagnostics.extend(representation.diagnostics().iter().cloned());

    if representation.value().layout() != DeclaredLayoutMode::C {
        return Ok(false);
    }

    let binding_context = compilation.binding_context(cancellation)?;

    let structure = binding_context
        .structure(*structure)
        .map_err(super::super::super::binder::binding_query_error)?
        .ok_or_else(|| {
            ForeignQueryFailure::missing(
                ForeignQueryContext::Symbol((*structure).into()),
                ForeignDataKind::StructureRecord,
            )
        })?;

    if !structure.generic_type_parameters().is_empty()
        || !structure.generic_const_parameters().is_empty()
        || structure.fields().len() != expected_fields.len()
    {
        return Ok(false);
    }

    let substitution = values.generic_substitution_data(*substitution);

    if !substitution.bindings().is_empty() {
        return Ok(false);
    }

    for (field, expected) in structure.fields().iter().zip(expected_fields) {
        let field = binding_context
            .resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(*field))
            .map_err(super::super::super::binder::binding_query_error)?;

        diagnostics.extend(field.diagnostics().iter().cloned());

        let Some(field_ty) = resolve_template_type(compilation, field.value(), cancellation, diagnostics)? else {
            return Ok(false);
        };

        let matches = abi_type_matches(compilation, field_ty, expected, cancellation, diagnostics)?;

        if !matches {
            return Ok(false);
        }
    }

    Ok(true)
}

pub(in crate::compilation) fn abi_type_matches(
    compilation: &Compilation,
    ty: TypeId,
    expected: &AbiField,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<bool, FactQueryError> {
    if let Some(field) = transparent_field(compilation, ty, cancellation, diagnostics)? {
        return abi_type_matches(compilation, field, expected, cancellation, diagnostics);
    }

    match expected {
        AbiField::NativePointer => Ok(raw_pointer_target(compilation, ty)?.is_some()
            || type_has_representation(compilation, ty, RepresentationRole::FunctionPointer)?),
        AbiField::Scalar(role) => type_has_representation(compilation, ty, *role),
        AbiField::Array { element, length } => {
            let checker =
                crate::compilation::checker::CompilationCheckerContext::new(compilation.binding_context(cancellation)?);

            let ty = bray_checker::normalize_type_valued_members(&checker, ty, diagnostics).map_err(
                |error| match error {
                    bray_checker::CheckerQueryError::Cancelled => FactQueryError::Cancelled,
                    bray_checker::CheckerQueryError::Upstream(error) => error,
                },
            )?;

            if diagnostics.has_errors() {
                return Ok(false);
            }

            let values = compilation.semantic_value_store()?;
            let data = values.type_data(ty);

            let TypeData::Array { element: actual_element, length: actual_length } = data else {
                return Ok(false);
            };

            let actual_length = values.constant_term_integer(*actual_length).and_then(|value| value.to_u64());

            Ok(actual_length == Some(*length) && type_has_representation(compilation, *actual_element, *element)?)
        }
        AbiField::Pointer(role) => raw_pointer_targets(compilation, ty, *role),
        AbiField::Struct(fields) => c_struct_matches(compilation, ty, fields, cancellation, diagnostics),
        AbiField::PointerStruct(fields) => {
            let Some(target) = raw_pointer_target(compilation, ty)? else {
                return Ok(false);
            };

            c_struct_matches(compilation, target, fields, cancellation, diagnostics)
        }
    }
}

/// Returns the field of a transparent product, which has the same ABI as the product.
fn transparent_field(
    compilation: &Compilation,
    ty: TypeId,
    cancellation: &CancellationToken,
    diagnostics: &mut DiagnosticBag,
) -> Result<Option<TypeId>, FactQueryError> {
    let TypeData::Named { definition, substitution } = compilation.semantic_value_store()?.type_data(ty) else {
        return Ok(None);
    };

    let representation = compilation.declared_type_representation_with_cancellation(*definition, cancellation)?;

    diagnostics.extend(representation.diagnostics().iter().cloned());

    if representation.value().layout() != DeclaredLayoutMode::Transparent {
        return Ok(None);
    }

    let fields = compilation.type_fields(*definition, *substitution, cancellation)?;

    Ok(match fields.as_deref() {
        Some([field]) => Some(field.ty),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use bray_compiler_known::RepresentationRole;
    use bray_diagnostics::{DiagnosticBag, DiagnosticKind};

    use super::{AbiField, c_struct_matches, resolve_template_type};

    use crate::test_support::{compilation, source_function};

    #[test]
    fn a_transparent_field_matches_what_its_one_field_matches() {
        let compilation = compilation(
            r#"
            module app;
            using core.memory;

            @layout(c)
            struct Record
            {
                hook: core.memory.SharedPointer<u8>;
            }

            func accept(pos value: Record) -> Record
            {
                return value;
            }
        "#,
        );

        let function = source_function(&compilation, "accept");

        let signature = compilation
            .callable_signature_template(function.into())
            .expect("fixture `callable_signature_template` call must succeed")
            .expect("successful fixture query must contain its expected result");

        let cancellation = crate::fact::CancellationToken::new();
        let mut diagnostics = DiagnosticBag::new();

        let ty = resolve_template_type(&compilation, signature.value().result(), &cancellation, &mut diagnostics)
            .expect("fixture template type must resolve")
            .expect("successful fixture query must contain its expected result");

        for (field, expected) in [
            (AbiField::Pointer(RepresentationRole::ScalarU8), true),
            (AbiField::NativePointer, true),
            (AbiField::Scalar(RepresentationRole::ScalarUsize), false),
        ] {
            assert_eq!(
                c_struct_matches(&compilation, ty, &[field], &cancellation, &mut diagnostics)
                    .expect("fixture `c_struct_matches` call must succeed"),
                expected
            );
        }

        assert!(!diagnostics.has_errors(), "{diagnostics:#?}");
    }

    #[test]
    fn native_record_arrays_match_the_exact_element_and_extent() {
        for (field, expected) in [
            ("[u8; 32]", true),
            ("[u8; 16 + 16]", true),
            ("[u8; 31]", false),
            ("[u64; 4]", false),
            ("[u8; 32 / 0]", false),
        ] {
            let compilation = compilation(&format!(
                r#"
                module app;

                @layout(c)
                struct Record
                {{
                    identity: {field};
                }}

                func accept(pos value: Record) -> Record
                {{
                    return value;
                }}
            "#
            ));

            let function = source_function(&compilation, "accept");

            let signature = compilation
                .callable_signature_template(function.into())
                .expect("fixture `callable_signature_template` call must succeed")
                .expect("successful fixture query must contain its expected result");

            let cancellation = crate::fact::CancellationToken::new();
            let mut diagnostics = DiagnosticBag::new();

            let ty = resolve_template_type(&compilation, signature.value().result(), &cancellation, &mut diagnostics)
                .expect("fixture template type must resolve")
                .expect("successful fixture query must contain its expected result");

            assert_eq!(
                c_struct_matches(
                    &compilation,
                    ty,
                    &[AbiField::Array { element: RepresentationRole::ScalarU8, length: 32 }],
                    &cancellation,
                    &mut diagnostics
                )
                .expect("fixture `c_struct_matches` call must succeed"),
                expected,
                "{field}"
            );

            let kinds = diagnostics.iter().map(|diagnostic| diagnostic.kind()).collect::<Vec<_>>();

            assert_eq!(
                kinds,
                if field == "[u8; 32 / 0]" {
                    vec![DiagnosticKind::CheckingConstantDivisionByZero]
                } else {
                    Vec::new()
                },
                "{field}"
            );
        }
    }
}
