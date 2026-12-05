use bray_bound_tree::{
    AnyBoundNodeId, BoundExpression, BoundExpressionId, BoundNodeOrigin, BoundPatternId,
    BoundStructuredExpressionKind,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{
    Diagnostic, DiagnosticExpressionCategory, DiagnosticId, DiagnosticKind, DiagnosticLabel,
    DiagnosticName,
    DiagnosticLabelKind, DiagnosticNamedType, DiagnosticNote, DiagnosticNoteKind,
    DiagnosticRelatedLocation, DiagnosticRelatedLocationKind, DiagnosticType,
    DiagnosticTypeArgument, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, AvailableCompilerKnownSymbols, ExternalSymbolKey, ExternalSymbolKeyData, GenericArgument,
    GenericSubstitutionId, NamedTypeSymbolId, SelfTypeContext, SymbolKey, SymbolKeyData, TypeData, TypeId,
};
use bray_syntax::SyntaxKind;

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

pub(crate) const fn expression_category(
    expression: &BoundExpression,
) -> DiagnosticExpressionCategory {
    match expression {
        BoundExpression::Block(_) => DiagnosticExpressionCategory::Block,
        BoundExpression::Literal(_) => DiagnosticExpressionCategory::Literal,
        BoundExpression::Name(_) | BoundExpression::UnresolvedReference(_) => {
            DiagnosticExpressionCategory::NameReference
        }
        BoundExpression::PatternReference(_) => DiagnosticExpressionCategory::PatternReference,
        BoundExpression::Unary(_) => DiagnosticExpressionCategory::UnaryOperation,
        BoundExpression::Binary(_) => DiagnosticExpressionCategory::BinaryOperation,
        BoundExpression::Assignment(_) => DiagnosticExpressionCategory::Assignment,
        BoundExpression::Call(_) | BoundExpression::ErrorCall(_) => {
            DiagnosticExpressionCategory::Call
        }
        BoundExpression::Conversion(_) | BoundExpression::ErrorConversion(_) => {
            DiagnosticExpressionCategory::Conversion
        }
        BoundExpression::AnonymousCallable(_) => DiagnosticExpressionCategory::AnonymousCallable,
        BoundExpression::Await(_) => DiagnosticExpressionCategory::Await,
        BoundExpression::Structured(expression) => match expression.kind() {
            BoundStructuredExpressionKind::Tuple
            | BoundStructuredExpressionKind::Array
            | BoundStructuredExpressionKind::RepeatedArray
            | BoundStructuredExpressionKind::Range
            | BoundStructuredExpressionKind::Unit
            | BoundStructuredExpressionKind::Absence => DiagnosticExpressionCategory::Aggregate,
            BoundStructuredExpressionKind::ElementIndex
            | BoundStructuredExpressionKind::SliceIndex => DiagnosticExpressionCategory::Indexing,
            BoundStructuredExpressionKind::NullablePropagation
            | BoundStructuredExpressionKind::ResultPropagation => {
                DiagnosticExpressionCategory::Propagation
            }
            BoundStructuredExpressionKind::ArrayGenerator
            | BoundStructuredExpressionKind::GeneralGenerator => {
                DiagnosticExpressionCategory::Generator
            }
            BoundStructuredExpressionKind::PatternTest
            | BoundStructuredExpressionKind::Condition
            | BoundStructuredExpressionKind::PatternBinding
            | BoundStructuredExpressionKind::Conditional
            | BoundStructuredExpressionKind::While
            | BoundStructuredExpressionKind::Loop
            | BoundStructuredExpressionKind::With
            | BoundStructuredExpressionKind::Borrow
            | BoundStructuredExpressionKind::TrustBoundary
            | BoundStructuredExpressionKind::Assertion
            | BoundStructuredExpressionKind::Catch
            | BoundStructuredExpressionKind::BooleanAllFold
            | BoundStructuredExpressionKind::BooleanAnyFold
            | BoundStructuredExpressionKind::Panic => DiagnosticExpressionCategory::ControlFlow,
        },
        BoundExpression::StructConstruction(_)
        | BoundExpression::BoxConstruction(_)
        | BoundExpression::LeadingDotVariant(_)
        | BoundExpression::UnqualifiedVariant(_) => DiagnosticExpressionCategory::Construction,
        BoundExpression::MemberAccess(_) => DiagnosticExpressionCategory::MemberAccess,
        BoundExpression::TraitQualifiedMember(_) => DiagnosticExpressionCategory::TraitMemberAccess,
        BoundExpression::ControlTransfer(_)
        | BoundExpression::For(_)
        | BoundExpression::Match(_) => DiagnosticExpressionCategory::ControlFlow,
        BoundExpression::Generator(_) => DiagnosticExpressionCategory::Generator,
        BoundExpression::Error(_) => DiagnosticExpressionCategory::Recovered,
    }
}

/// Describes one semantic type through the stable diagnostic vocabulary.
pub fn diagnostic_type<C>(
    context: &C,
    ty: TypeId,
) -> Result<DiagnosticType, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    diagnostic_type_at_depth(context, ty, 0)
}

fn diagnostic_type_at_depth<C>(
    context: &C,
    ty: TypeId,
    depth: usize,
) -> Result<DiagnosticType, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    if depth >= DiagnosticType::NESTING_LIMIT {
        return Ok(DiagnosticType::Unknown);
    }

    let data = context.semantic_values().type_data(ty);

    let diagnostic = match data {
        TypeData::ExactInteger { .. } => {
            panic!("post-checking exact intermediate has no source-visible diagnostic type: {ty:?}")
        }
        TypeData::Error => DiagnosticType::Error,
        TypeData::Named {
            definition,
            substitution,
        } => match diagnostic_named_representation(
            context.available_compiler_known_symbols(),
            *definition,
        ) {
            Some(diagnostic) => diagnostic,
            None => diagnostic_named_application(context, *definition, *substitution, depth + 1)?,
        },
        TypeData::TypeParameter(_) => DiagnosticType::TypeParameter,
        TypeData::ContextualSelf(_) => DiagnosticType::ContextualSelf,
        TypeData::TypeValuedMemberProjection { .. } => DiagnosticType::TypeValuedMember,
        TypeData::Tuple(elements) => {
            let count = u64::try_from(elements.len()).unwrap_or(u64::MAX);

            DiagnosticType::Tuple(count)
        }
        TypeData::Array { .. } | TypeData::FlexibleArray(_) => DiagnosticType::Array,
        TypeData::Slice(_) => DiagnosticType::Slice,
        TypeData::Generator(_) => DiagnosticType::Generator,
        TypeData::Nullable(_) => DiagnosticType::Nullable,
        TypeData::Borrow { kind, target } => DiagnosticType::Borrow {
            kind: diagnostic_borrow_kind(*kind),
            target: Box::new(diagnostic_type_at_depth(context, *target, depth + 1)?),
        },
        TypeData::TraitView(_) => DiagnosticType::TraitView,
        TypeData::OwnedIndirection { .. } => DiagnosticType::OwnedIndirection,
        TypeData::Callable(callable) => DiagnosticType::Callable {
            parameters: callable.parameters().iter().map(|parameter| {
                Ok(bray_symbols::diagnostic_callable_parameter(
                    parameter.name(), parameter.position(), parameter.mode(),
                    diagnostic_type_at_depth(context, parameter.ty(), depth + 1)?,
                ))
            }).collect::<Result<_, CheckerQueryError<C::UpstreamError>>>()?,
            variadic: callable.is_variadic(),
            result: Box::new(diagnostic_type_at_depth(context, callable.result(), depth + 1)?),
            constness: bray_symbols::diagnostic_callable_constness(callable.constness()),
            execution: bray_symbols::diagnostic_callable_execution(callable.execution()),
            trust: bray_symbols::diagnostic_callable_trust(callable.trust()),
            abi: bray_symbols::diagnostic_callable_abi(callable.abi()),
        },
    };

    Ok(diagnostic)
}

/// Preserves a checked borrow capability in structured diagnostics.
pub const fn diagnostic_borrow_kind(kind: bray_symbols::BorrowKind) -> bray_diagnostics::DiagnosticBorrowKind {
    match kind {
        bray_symbols::BorrowKind::Shared => bray_diagnostics::DiagnosticBorrowKind::Shared,
        bray_symbols::BorrowKind::Mutable => bray_diagnostics::DiagnosticBorrowKind::Mutable,
    }
}

pub(crate) fn expression_span<C>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
) -> SourceSpan
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(expression) = request.view().expression(expression) else {
        panic!(
            "expression {:?} must have a committed node and inference input",
            expression
        );
    };

    source_span(request, expression.origin())
}

/// Returns the source text of a whole expression.
pub(crate) fn expression_text<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>, expression: BoundExpressionId,
) -> String {
    let Some(expression) = request.view().expression(expression) else {
        panic!("expression {expression:?} must belong to the checked unit");
    };

    request.source(expression.origin().source_anchor()).text().to_owned()
}

pub(crate) fn bound_node_origin<C>(
    request: CheckerUnitView<'_, C>,
    node: AnyBoundNodeId,
) -> Option<BoundNodeOrigin>
where
    C: CheckerRequestContext + ?Sized,
{
    match node {
        AnyBoundNodeId::Expression(expression) => request
            .view()
            .expression(expression)
            .map(BoundExpression::origin),
        AnyBoundNodeId::Pattern(pattern) => request
            .view()
            .pattern(pattern)
            .map(bray_bound_tree::BoundPattern::origin),
        AnyBoundNodeId::Block(block) => request
            .view()
            .block(block)
            .map(bray_bound_tree::BoundBlock::origin),
        AnyBoundNodeId::CallableBody(body) => request
            .view()
            .callable_body(body)
            .copied()
            .map(bray_bound_tree::BoundCallableBody::origin),
    }
}

pub(crate) fn pattern_span<C>(
    request: CheckerUnitView<'_, C>,
    pattern: BoundPatternId,
) -> SourceSpan
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(pattern) = request.view().pattern(pattern) else {
        panic!(
            "bound node {:?} must belong to the committed tree and checked inputs",
            pattern
        );
    };

    source_span(request, pattern.origin())
}

pub(crate) fn diagnostic_id(index: usize) -> DiagnosticId {
    DiagnosticId::from_index(index)
}

fn source_span<C>(request: CheckerUnitView<'_, C>, origin: BoundNodeOrigin) -> SourceSpan
where
    C: CheckerRequestContext + ?Sized,
{
    request.source(origin.source_anchor()).span()
}

fn diagnostic_named_application<C>(
    context: &C,
    definition: NamedTypeSymbolId,
    substitution: GenericSubstitutionId,
    depth: usize,
) -> Result<DiagnosticType, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(Some(name)) = available_diagnostic_value(context.member_name(definition.into_any()))?
    else {
        return Ok(DiagnosticType::Unknown);
    };

    let Some(Some(key)) = available_diagnostic_value(context.symbol_key(definition.into_any()))?
    else {
        return Ok(DiagnosticType::Unknown);
    };

    let substitution = context
        .semantic_values()
        .generic_substitution_data(substitution);

    let path = diagnostic_symbol_path(key, name.as_str());

    let arguments = substitution
        .bindings()
        .iter()
        .map(|binding| match binding.argument() {
            GenericArgument::Type(ty) => {
                diagnostic_type_at_depth(context, ty, depth).map(DiagnosticTypeArgument::Type)
            }
            GenericArgument::Constant(_) => Ok(DiagnosticTypeArgument::Constant),
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(DiagnosticType::Named(DiagnosticNamedType::new(
        path, arguments,
    )))
}

/// The path that names a declaration in a message. Constructors and lifecycle members are named after their type.
pub fn declaration_path<C: CheckerRequestContext + ?Sized>(
    context: &C,
    symbol: AnySymbolId,
) -> Result<Vec<DiagnosticName>, CheckerQueryError<C::UpstreamError>> {
    let lifecycle = match symbol {
        AnySymbolId::Constructor(_) => Some(None),
        AnySymbolId::Finalizer(_) | AnySymbolId::TraitFinalizerRequirement(_) => Some(Some(SyntaxKind::FinalizeKeyword)),
        AnySymbolId::Destructor(_) | AnySymbolId::TraitDestructorRequirement(_) => Some(Some(SyntaxKind::DestructKeyword)),
        AnySymbolId::ScopeEnter(_) | AnySymbolId::TraitScopeEnterRequirement(_) | AnySymbolId::TraitScopeEnterFulfillment(_) => Some(Some(SyntaxKind::EnterKeyword)),
        AnySymbolId::ScopeExit(_) | AnySymbolId::TraitScopeExitRequirement(_) | AnySymbolId::TraitScopeExitFulfillment(_) => Some(Some(SyntaxKind::ExitKeyword)),
        _ => None,
    };

    if let Some(keyword) = lifecycle {
        let owner = context.enclosing_self_type_context(symbol)?
            .unwrap_or_else(|| panic!("condition lifecycle {symbol:?} retains its source/imported Self context"));

        let owner = match owner {
            SelfTypeContext::Implementation(implementation) => {
                let subject = context.implementation_subject_type(implementation)?;

                assert!(!subject.diagnostics().has_errors(), "checked lifecycle belongs to valid implementation {implementation:?}");

                let subject = context.semantic_values().unborrowed_type(*subject.value());

                let TypeData::Named { definition, .. } = *context.semantic_values().type_data(subject) else {
                    panic!("checked implementation {implementation:?} retains a named subject");
                };

                definition.into_any()
            }
            owner => owner.symbol(),
        };

        let mut path = declaration_path(context, owner)?;

        if let Some(keyword) = keyword {
            path.push(DiagnosticName::new(keyword.fixed_text().expect("lifecycle keyword has source spelling")));
        }

        return Ok(path);
    }

    let name = context.member_name(symbol)?
        .unwrap_or_else(|| panic!("checked named condition symbol {symbol:?} retains its name"));

    let key = context.symbol_key(symbol)?.expect("checked named condition symbol retains its key");

    Ok(diagnostic_symbol_path(key, name.as_str()))
}

pub(crate) fn diagnostic_symbol_path(key: &SymbolKey, name: &str) -> Vec<DiagnosticName> {
    let mut path = Vec::new();

    if let SymbolKeyData::External(key) = key.data() {
        path.push(DiagnosticName::new(key.package_identity().as_str()));
    }

    path.extend(
        symbol_module_path(key)
            .into_iter()
            .flat_map(bray_symbols::ModulePathKey::segments)
            .map(DiagnosticName::new),
    );

    path.push(DiagnosticName::new(name));

    path
}

fn symbol_module_path(key: &SymbolKey) -> Option<&bray_symbols::ModulePathKey> {
    match key.data() {
        SymbolKeyData::Module { path, .. } => Some(path),
        SymbolKeyData::SourceDeclaration { owner, .. } => symbol_module_path(owner),
        SymbolKeyData::Synthesized(key) => symbol_module_path(key.subject()),
        SymbolKeyData::External(key) => external_symbol_module_path(key),
        SymbolKeyData::Root(_) | SymbolKeyData::CompilerKnownDeclaration { .. } => None,
    }
}

fn external_symbol_module_path(key: &ExternalSymbolKey) -> Option<&bray_symbols::ModulePathKey> {
    match key.data() {
        ExternalSymbolKeyData::Module { path, .. } => Some(path),
        ExternalSymbolKeyData::Declaration { owner, .. }
        | ExternalSymbolKeyData::Synthesized { owner, .. } => external_symbol_module_path(owner),
        ExternalSymbolKeyData::Package(_) => None,
    }
}

fn available_diagnostic_value<T, Upstream>(
    result: crate::CheckerQueryResult<T, Upstream>,
) -> Result<Option<T>, CheckerQueryError<Upstream>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(crate::CheckerQueryError::Cancelled) => Ok(None),
        Err(crate::CheckerQueryError::Upstream(error)) => Err(CheckerQueryError::Upstream(error)),
    }
}

fn diagnostic_named_representation(
    available: &AvailableCompilerKnownSymbols,
    definition: NamedTypeSymbolId,
) -> Option<DiagnosticType> {
    let NamedTypeSymbolId::Struct(definition) = definition else {
        return None;
    };

    available
        .symbol_representation(definition)
        .and_then(diagnostic_representation)
}

pub(crate) const fn diagnostic_representation(role: RepresentationRole) -> Option<DiagnosticType> {
    match role {
        RepresentationRole::ScalarBool => Some(DiagnosticType::Boolean),
        RepresentationRole::ScalarChar => Some(DiagnosticType::Character),
        RepresentationRole::ScalarI8 => Some(DiagnosticType::I8),
        RepresentationRole::ScalarI16 => Some(DiagnosticType::I16),
        RepresentationRole::ScalarI32 => Some(DiagnosticType::I32),
        RepresentationRole::ScalarI64 => Some(DiagnosticType::I64),
        RepresentationRole::ScalarI128 => Some(DiagnosticType::I128),
        RepresentationRole::ScalarU8 => Some(DiagnosticType::U8),
        RepresentationRole::ScalarU16 => Some(DiagnosticType::U16),
        RepresentationRole::ScalarU32 => Some(DiagnosticType::U32),
        RepresentationRole::ScalarU64 => Some(DiagnosticType::U64),
        RepresentationRole::ScalarU128 => Some(DiagnosticType::U128),
        RepresentationRole::ScalarIsize => Some(DiagnosticType::Isize),
        RepresentationRole::ScalarUsize => Some(DiagnosticType::Usize),
        RepresentationRole::ScalarR16 => Some(DiagnosticType::R16),
        RepresentationRole::ScalarR32 => Some(DiagnosticType::R32),
        RepresentationRole::ScalarR64 => Some(DiagnosticType::R64),
        RepresentationRole::ScalarR128 => Some(DiagnosticType::R128),
        RepresentationRole::ScalarC32 => Some(DiagnosticType::C32),
        RepresentationRole::ScalarC64 => Some(DiagnosticType::C64),
        RepresentationRole::ScalarC128 => Some(DiagnosticType::C128),
        RepresentationRole::ScalarC256 => Some(DiagnosticType::C256),
        RepresentationRole::Unit => Some(DiagnosticType::Unit),
        RepresentationRole::Never => Some(DiagnosticType::Never),
        RepresentationRole::String => Some(DiagnosticType::String),
        RepresentationRole::RawPointer
        | RepresentationRole::FunctionPointer
        | RepresentationRole::Range
        | RepresentationRole::DevicePointer
        | RepresentationRole::Atomic
        | RepresentationRole::Uninit
        | RepresentationRole::Result
        | RepresentationRole::RunResult
        | RepresentationRole::PanicReport
        | RepresentationRole::ConversionError
        | RepresentationRole::Future
        | RepresentationRole::Task
        | RepresentationRole::BooleanTrue
        | RepresentationRole::BooleanFalse
        | RepresentationRole::UnitValue
        | RepresentationRole::NoneValue => None,
    }
}

pub(crate) fn escaping_storage_dependency_diagnostic(
    id: DiagnosticId,
    primary: SourceSpan,
    dependency: SourceSpan,
) -> Diagnostic {
    Diagnostic::new(
        id,
        DiagnosticKind::CheckingEscapingStorageDependency,
        SeverityKind::Error,
    )
    .with_primary_span(primary)
    .with_label(DiagnosticLabel::primary(
        DiagnosticLabelKind::EscapingStorageDependency,
        primary,
    ))
    .with_related_location(DiagnosticRelatedLocation::new(
        DiagnosticRelatedLocationKind::DependencyStorageOrigin,
        dependency,
    ))
    .with_note(DiagnosticNote::new(
        DiagnosticNoteKind::EscapingStorageDependencyResolution,
    ))
}

/// Attaches caller context to diagnostics that have no more specific source location.
pub(crate) fn anchor_diagnostics(
    diagnostics: &mut bray_diagnostics::DiagnosticBag,
    label: DiagnosticLabelKind,
    source: impl FnOnce() -> Option<SourceSpan>,
) {
    if !diagnostics
        .iter()
        .any(|diagnostic| diagnostic.primary_span().is_none())
    {
        return;
    }

    let Some(span) = source() else {
        return;
    };

    *diagnostics = diagnostics
        .iter()
        .map(|diagnostic| {
            if diagnostic.primary_span().is_some() {
                diagnostic.clone()
            } else {
                diagnostic
                    .clone()
                    .with_primary_span(span)
                    .with_label(bray_diagnostics::DiagnosticLabel::primary(label, span))
            }
        })
        .collect();
}

pub(crate) fn report_cleanup_recursion_limit<C: crate::CheckerRequestContext + ?Sized>(
    request: crate::CheckerUnitView<'_, C>,
    owner: Option<bray_symbols::AnySymbolId>,
    actual: usize,
    maximum: usize,
    diagnostics: &mut bray_diagnostics::DiagnosticBag,
) {
    use bray_diagnostics::{DiagnosticArg, DiagnosticArgName, DiagnosticArgValue};

    let source = request.unit().key().source().syntax();
    let span = SourceSpan::new(source.source_id(), source.range());

    let name = owner
        .and_then(|owner| request.symbols().member_name(owner))
        .map_or_else(
            || {
                DiagnosticArg::new(
                    DiagnosticArgName::DeclarationName,
                    DiagnosticArgValue::SyntaxKind(source.syntax_kind()),
                )
            },
            |name| DiagnosticArg::declaration_name(bray_diagnostics::DiagnosticName::new(name.as_str())),
        );

    diagnostics.add(
        Diagnostic::new(
            diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingCleanupRecursionLimitExceeded,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::CleanupRecursionLimitExceeded,
            span,
        ))
        .with_arg(name)
        .with_arg(DiagnosticArg::actual_count(
            u64::try_from(actual).expect("cleanup depth fits diagnostic count"),
        ))
        .with_arg(DiagnosticArg::maximum_count(
            u64::try_from(maximum).expect("semantic recursion limit fits diagnostic count"),
        ))
        .with_note(DiagnosticNote::new(
            DiagnosticNoteKind::SimplifyRecursiveCleanup,
        )),
    );
}

#[cfg(test)]
mod tests {
    use bray_symbols::{
        ExternalSymbolKey, ModulePathKey, PackageIdentity, SymbolKey, SymbolKind, SymbolName,
    };

    use super::diagnostic_symbol_path;

    #[test]
    fn imported_diagnostic_paths_include_the_defining_package() {
        let first = imported_type_path("first.package");
        let second = imported_type_path("second.package");

        assert_eq!(first, ["first.package", "shared", "Value"]);
        assert_eq!(second, ["second.package", "shared", "Value"]);
        assert_ne!(first, second);
    }

    fn imported_type_path(package: &str) -> Vec<bray_diagnostics::DiagnosticName> {
        let package = PackageIdentity::try_new(package)
            .unwrap_or_else(|| panic!("test package identity must be valid"));

        let module = ModulePathKey::try_new(["shared"])
            .unwrap_or_else(|| panic!("test module path must be valid"));

        let module = ExternalSymbolKey::module(ExternalSymbolKey::package(package), module)
            .unwrap_or_else(|| panic!("test module key must be valid"));

        let name = SymbolName::try_new("Value")
            .unwrap_or_else(|| panic!("test symbol name must be valid"));

        let declaration = ExternalSymbolKey::named(module, SymbolKind::Struct, name)
            .unwrap_or_else(|| panic!("test declaration key must be valid"));

        diagnostic_symbol_path(&SymbolKey::external(declaration), "Value")
    }
}
