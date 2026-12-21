use bray_diagnostics::{
    DiagnosticFailureField, DiagnosticForeignQueryFailure, DiagnosticForeignQueryReason, DiagnosticPresentedValue,
    DiagnosticSnippet, DiagnosticSourceRole,
};

use crate::compilation::{ForeignQueryContext, ForeignQueryError, ForeignQueryFailure};
use crate::fact::diagnostic_context::{boolean_field, count_field, identity_field, key_field, natural, push_symbol};

pub(super) fn diagnostic_foreign_query_failure(error: &ForeignQueryError) -> DiagnosticForeignQueryFailure {
    use ForeignQueryFailure as Failure;

    match error.cause() {
        Failure::NumericOverflow { context, value, target } => {
            let mut fields = foreign_query_context(context);

            fields.push(key_field("integer_width", foreign_integer_width(*target)));

            DiagnosticForeignQueryFailure::new(DiagnosticForeignQueryReason::NumericOverflow, fields)
                .with_presented_values([DiagnosticPresentedValue::ActualValue(natural(*value))])
        }
        Failure::ConflictingSourceRoles { function, runtime, platform } => DiagnosticForeignQueryFailure::new(
            DiagnosticForeignQueryReason::ConflictingSourceRoles,
            [identity_field("function", function)],
        )
        .with_presented_values([
            DiagnosticPresentedValue::RuntimeRole(runtime.diagnostic_role()),
            DiagnosticPresentedValue::PlatformRole(DiagnosticSnippet::of(platform)),
        ]),
        Failure::DuplicateSourceRole { function, first, duplicate } => DiagnosticForeignQueryFailure::new(
            DiagnosticForeignQueryReason::DuplicateSourceRole,
            [identity_field("function", function)],
        )
        .with_presented_values([
            DiagnosticPresentedValue::FirstRole(foreign_source_role(*first)),
            DiagnosticPresentedValue::DuplicateRole(foreign_source_role(*duplicate)),
        ]),
    }
}

const fn foreign_integer_width(width: crate::compilation::ForeignIntegerWidth) -> &'static str {
    match width {
        crate::compilation::ForeignIntegerWidth::U64 => "u64",
    }
}

fn foreign_source_role(role: crate::compilation::ForeignSourceRole) -> DiagnosticSourceRole {
    match role {
        crate::compilation::ForeignSourceRole::Runtime(role) => DiagnosticSourceRole::Runtime(role.diagnostic_role()),
        crate::compilation::ForeignSourceRole::Platform(role) => {
            DiagnosticSourceRole::Platform(DiagnosticSnippet::of(&role))
        }
    }
}

fn foreign_query_context(context: &ForeignQueryContext) -> Vec<DiagnosticFailureField> {
    use ForeignQueryContext as Context;

    let mut fields = Vec::new();

    let kind = match context {
        Context::Symbol(symbol) => {
            push_symbol(&mut fields, "symbol_kind", "symbol", *symbol);

            "symbol"
        }
        Context::Function(function) => {
            push_symbol(&mut fields, "symbol_kind", "symbol", (*function).into());

            "function"
        }
        Context::Static(value) => {
            push_symbol(&mut fields, "symbol_kind", "symbol", (*value).into());

            "static"
        }
        Context::Directive(anchor) => {
            fields.extend([
                count_field("source", u64::from(anchor.source_id().raw())),
                count_field("source_start", u64::from(anchor.full_range().start().bytes())),
                count_field("source_end", u64::from(anchor.full_range().end().bytes())),
                boolean_field("source_recovered", anchor.is_recovered()),
            ]);

            "directive"
        }
        Context::Source(source) => {
            fields.push(count_field("source", u64::from(source.raw())));

            "source"
        }
        Context::Substitution(substitution) => {
            fields.push(identity_field("substitution", substitution));

            "substitution"
        }
        Context::CompilerKnownRepresentation { role, ty } => {
            fields.push(key_field("representation_role", role.as_str()));

            if let Some(ty) = ty {
                fields.push(identity_field("semantic_type", ty));
            }

            "compiler_known_representation"
        }
        Context::PlatformService(role) => {
            fields.push(key_field("platform_service_role", role.as_str()));

            "platform_service"
        }
    };

    fields.insert(0, key_field("foreign_context_kind", kind));

    fields
}

#[cfg(test)]
mod tests {
    use bray_symbols::{FunctionSymbolId, SymbolId};

    use super::{diagnostic_foreign_query_failure, foreign_query_context};
    use crate::compilation::{ForeignQueryContext, ForeignQueryError, ForeignQueryFailure};

    #[test]
    fn foreign_query_conversion_uses_typed_function_and_cause_fields() {
        let error = ForeignQueryError::from(ForeignQueryFailure::ConflictingSourceRoles {
            function: FunctionSymbolId::from_symbol_id(SymbolId::new(13)),
            runtime: bray_runtime_interface::RuntimeAbiRole::RootExecution,
            platform: bray_runtime_interface::PlatformServiceRole::StandardOutputFlush,
        });

        let failure = diagnostic_foreign_query_failure(&error);

        assert_eq!(failure.as_str(), "foreign_query_conflicting_source_roles");

        assert!(failure.context().iter().any(|field| field.name() == "function"));

        assert_eq!(
            failure.presented_values(),
            [
                bray_diagnostics::DiagnosticPresentedValue::RuntimeRole(
                    bray_diagnostics::DiagnosticRuntimeRole::RootExecution
                ),
                bray_diagnostics::DiagnosticPresentedValue::PlatformRole(bray_diagnostics::DiagnosticSnippet::of(
                    &bray_runtime_interface::PlatformServiceRole::StandardOutputFlush,
                )),
            ]
        );
    }

    #[test]
    fn foreign_context_preserves_compiler_known_and_platform_roles() {
        let representation = foreign_query_context(&ForeignQueryContext::CompilerKnownRepresentation {
            role: bray_compiler_known::RepresentationRole::ScalarBool,
            ty: None,
        });

        let platform = foreign_query_context(&ForeignQueryContext::PlatformService(
            bray_runtime_interface::PlatformServiceRole::StandardOutputWrite,
        ));

        assert_eq!(representation[1].name(), "representation_role");

        assert_eq!(
            representation[1].value(),
            &bray_diagnostics::DiagnosticFailureValue::Key("ScalarBool")
        );

        assert_eq!(platform[1].name(), "platform_service_role");

        assert_eq!(
            platform[1].value(),
            &bray_diagnostics::DiagnosticFailureValue::Key("platform.standard_output.write")
        );
    }
}
