use bray_bound_tree::{
    BoundBlockId, BoundExpression, BoundExpressionId, BoundNodeOrigin, BoundPatternId, BoundStructuredExpressionKind,
};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{
    Diagnostic, DiagnosticExpressionCategory, DiagnosticId, DiagnosticKind, DiagnosticLabel, DiagnosticLabelKind,
    DiagnosticName, DiagnosticNamedType, DiagnosticNote, DiagnosticNoteKind, DiagnosticRelatedLocation,
    DiagnosticRelatedLocationKind, DiagnosticType, DiagnosticTypeArgument, SeverityKind,
};
use bray_source::SourceSpan;
use bray_symbols::{
    AnySymbolId, AvailableCompilerKnownSymbols, ExternalSymbolKey, ExternalSymbolKeyData, GenericArgument,
    GenericSubstitutionId, NamedTypeSymbolId, SelfTypeContext, SymbolKey, SymbolKeyData, SymbolName,
    TraitApplicationId, TypeData, TypeId,
};
use bray_syntax::SyntaxKind;

use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

pub(crate) const fn expression_category(expression: &BoundExpression) -> DiagnosticExpressionCategory {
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
        BoundExpression::Call(_) | BoundExpression::ErrorCall(_) => DiagnosticExpressionCategory::Call,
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
            BoundStructuredExpressionKind::ElementIndex | BoundStructuredExpressionKind::SliceIndex => {
                DiagnosticExpressionCategory::Indexing
            }
            BoundStructuredExpressionKind::NullablePropagation | BoundStructuredExpressionKind::ResultPropagation => {
                DiagnosticExpressionCategory::Propagation
            }
            BoundStructuredExpressionKind::ArrayGenerator | BoundStructuredExpressionKind::GeneralGenerator => {
                DiagnosticExpressionCategory::Generator
            }
            BoundStructuredExpressionKind::Borrow => DiagnosticExpressionCategory::Borrow,
            BoundStructuredExpressionKind::PatternTest
            | BoundStructuredExpressionKind::Condition
            | BoundStructuredExpressionKind::PatternBinding
            | BoundStructuredExpressionKind::Conditional
            | BoundStructuredExpressionKind::While
            | BoundStructuredExpressionKind::Loop
            | BoundStructuredExpressionKind::With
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
        BoundExpression::ControlTransfer(_) | BoundExpression::For(_) | BoundExpression::Match(_) => {
            DiagnosticExpressionCategory::ControlFlow
        }
        BoundExpression::Generator(_) => DiagnosticExpressionCategory::Generator,
        BoundExpression::Error(_) => DiagnosticExpressionCategory::Recovered,
    }
}

/// Describes one semantic type through the stable diagnostic vocabulary.
pub fn diagnostic_type<C>(context: &C, ty: TypeId) -> Result<DiagnosticType, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    diagnostic_type_within(context, ty, &mut { DiagnosticType::PART_LIMIT })
}

/// Describes a type in at most as many parts as `budget` has left.
pub fn diagnostic_type_within<C>(
    context: &C,
    ty: TypeId,
    budget: &mut usize,
) -> Result<DiagnosticType, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(remaining) = budget.checked_sub(1) else {
        return Ok(DiagnosticType::Elided);
    };

    *budget = remaining;

    let data = context.semantic_values().type_data(ty);

    let diagnostic = match data {
        TypeData::ExactInteger { .. } => {
            panic!("post-checking exact intermediate has no source-visible diagnostic type: {ty:?}")
        }
        TypeData::Error => DiagnosticType::Error,
        TypeData::Named { definition, substitution } => {
            match diagnostic_named_representation(context.available_compiler_known_symbols(), *definition) {
                Some(diagnostic) => diagnostic,
                None => diagnostic_application(context, definition.into_any(), *substitution, budget)?
                    .map_or(DiagnosticType::Unknown, DiagnosticType::Named),
            }
        }
        TypeData::TypeParameter(parameter) => diagnostic_generic_parameter(context, (*parameter).into())?,
        TypeData::ContextualSelf(_) => DiagnosticType::ContextualSelf,
        TypeData::TypeValuedMemberProjection { subject, application, member } => {
            let subject = Box::new(diagnostic_type_within(context, *subject, budget)?);
            let application = diagnostic_trait_application(context, *application, budget)?;
            let member = available_diagnostic_value(context.member_name((*member).into()))?.flatten();

            match application.zip(member) {
                Some((application, member)) => DiagnosticType::TypeValuedMember {
                    subject,
                    application,
                    member: DiagnosticName::of(member),
                },
                None => DiagnosticType::Unknown,
            }
        }
        TypeData::Tuple(elements) => DiagnosticType::Tuple(
            elements
                .iter()
                .map(|element| diagnostic_type_within(context, *element, budget))
                .collect::<Result<_, _>>()?,
        ),
        TypeData::Array { element, length } => DiagnosticType::Array {
            element: Box::new(diagnostic_type_within(context, *element, budget)?),
            length: Box::new(crate::portable_condition::constant_value(context, *length, budget)?),
        },
        TypeData::FlexibleArray(element) => {
            DiagnosticType::FlexibleArray(Box::new(diagnostic_type_within(context, *element, budget)?))
        }
        TypeData::Slice(element) => DiagnosticType::Slice(Box::new(diagnostic_type_within(context, *element, budget)?)),
        TypeData::Generator(element) => {
            DiagnosticType::Generator(Box::new(diagnostic_type_within(context, *element, budget)?))
        }
        TypeData::Nullable(value) => {
            DiagnosticType::Nullable(Box::new(diagnostic_type_within(context, *value, budget)?))
        }
        TypeData::Borrow { kind, target } => DiagnosticType::Borrow {
            kind: diagnostic_borrow_kind(*kind),
            target: Box::new(diagnostic_type_within(context, *target, budget)?),
        },
        TypeData::TraitView(application) => diagnostic_trait_application(context, *application, budget)?
            .map_or(DiagnosticType::Unknown, DiagnosticType::TraitView),
        TypeData::OwnedIndirection { storage, target } => DiagnosticType::OwnedIndirection {
            storage: match is_default_storage(context, *storage) {
                true => None,
                false => Some(Box::new(diagnostic_type_within(context, *storage, budget)?)),
            },
            target: Box::new(diagnostic_type_within(context, *target, budget)?),
        },
        TypeData::Callable(callable) => DiagnosticType::Callable {
            parameters: callable
                .parameters()
                .iter()
                .map(|parameter| {
                    Ok(bray_symbols::diagnostic_callable_parameter(
                        parameter.name(),
                        parameter.position(),
                        parameter.mode(),
                        diagnostic_type_within(context, parameter.ty(), budget)?,
                    ))
                })
                .collect::<Result<_, CheckerQueryError<C::UpstreamError>>>()?,
            variadic: callable.is_variadic(),
            result: Box::new(diagnostic_type_within(context, callable.result(), budget)?),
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

pub(crate) fn expression_span<C>(request: CheckerUnitView<'_, C>, expression: BoundExpressionId) -> SourceSpan
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(expression) = request.view().expression(expression) else {
        panic!("expression {:?} must have a committed node and inference input", expression);
    };

    source_span(request, expression.origin())
}

/// Returns the source text of a whole expression.
pub(crate) fn expression_snippet<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    expression: BoundExpressionId,
) -> bray_diagnostics::DiagnosticSnippet {
    let Some(expression) = request.view().expression(expression) else {
        panic!("expression {expression:?} must belong to the checked unit");
    };

    request.source(expression.origin().source_anchor()).snippet()
}

pub(crate) fn block_span<C>(request: CheckerUnitView<'_, C>, block: BoundBlockId) -> SourceSpan
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(block) = request.view().block(block) else {
        panic!("block {block:?} must belong to the checked unit");
    };

    source_span(request, block.origin())
}

pub(crate) fn pattern_span<C>(request: CheckerUnitView<'_, C>, pattern: BoundPatternId) -> SourceSpan
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(pattern) = request.view().pattern(pattern) else {
        panic!("bound node {:?} must belong to the committed tree and checked inputs", pattern);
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

/// Describes a generic parameter by its name.
pub fn diagnostic_generic_parameter<C>(
    context: &C,
    parameter: AnySymbolId,
) -> Result<DiagnosticType, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    Ok(available_diagnostic_value(context.member_name(parameter))?
        .flatten()
        .map_or(DiagnosticType::Unknown, |name| {
            DiagnosticType::TypeParameter(DiagnosticName::of(name))
        }))
}

/// Whether a box type leaves this storage out, because it is the default one.
pub fn is_default_storage<C>(context: &C, storage: TypeId) -> bool
where
    C: CheckerRequestContext + ?Sized,
{
    let TypeData::Named {
        definition: NamedTypeSymbolId::Struct(definition), ..
    } = *context.semantic_values().type_data(storage)
    else {
        return false;
    };

    context.available_compiler_known_symbols().provider().heap_storage_policy() == Some(definition)
}

fn diagnostic_trait_application<C>(
    context: &C,
    application: TraitApplicationId,
    budget: &mut usize,
) -> Result<Option<DiagnosticNamedType>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let application = context.semantic_values().trait_application_data(application);

    diagnostic_application(context, application.definition().into(), application.substitution(), budget)
}

fn diagnostic_application<C>(
    context: &C,
    definition: AnySymbolId,
    substitution: GenericSubstitutionId,
    budget: &mut usize,
) -> Result<Option<DiagnosticNamedType>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(path) = diagnostic_declaration_path(context, definition)? else {
        return Ok(None);
    };

    let arguments = diagnostic_generic_arguments(context, substitution, budget)?;

    Ok(Some(DiagnosticNamedType::new(path, arguments)))
}

pub(crate) fn diagnostic_generic_arguments<C>(
    context: &C,
    substitution: GenericSubstitutionId,
    budget: &mut usize,
) -> Result<Vec<DiagnosticTypeArgument>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    context
        .semantic_values()
        .generic_substitution_data(substitution)
        .bindings()
        .iter()
        .map(|binding| diagnostic_generic_argument(context, binding.argument(), budget))
        .collect()
}

/// Describes a generic argument in at most as many parts as `budget` has left.
pub fn diagnostic_generic_argument<C>(
    context: &C,
    argument: GenericArgument,
    budget: &mut usize,
) -> Result<DiagnosticTypeArgument, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    match argument {
        GenericArgument::Type(ty) => diagnostic_type_within(context, ty, budget).map(DiagnosticTypeArgument::Type),
        GenericArgument::Constant(term) => {
            crate::portable_condition::constant_value(context, term, budget).map(DiagnosticTypeArgument::Constant)
        }
    }
}

/// Returns the path that names a type or a trait, when the declaration has a name to show.
pub fn diagnostic_declaration_path<C>(
    context: &C,
    definition: AnySymbolId,
) -> Result<Option<Vec<DiagnosticName>>, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(name) = available_diagnostic_value(context.member_name(definition))? else {
        return Ok(None);
    };

    // A hidden compiler-owned type, such as the cursor of a consuming loop, has no ordinary member name.
    let Some(name) = name.or_else(|| {
        let definition = match definition {
            AnySymbolId::Struct(definition) => NamedTypeSymbolId::Struct(definition),
            AnySymbolId::Union(definition) => NamedTypeSymbolId::Union(definition),
            _ => return None,
        };

        context
            .available_compiler_known_symbols()
            .provider()
            .internal_type_name(definition)
    }) else {
        return Ok(None);
    };

    let Some(Some(key)) = available_diagnostic_value(context.symbol_key(definition))? else {
        return Ok(None);
    };

    Ok(Some(diagnostic_symbol_path(key, name)))
}

/// The path that names a declaration in a message. Constructors and lifecycle members are named after their type.
pub fn declaration_path<C: CheckerRequestContext + ?Sized>(
    context: &C,
    symbol: AnySymbolId,
) -> Result<Vec<DiagnosticName>, CheckerQueryError<C::UpstreamError>> {
    let lifecycle = match symbol {
        AnySymbolId::Constructor(_) => Some(None),
        AnySymbolId::Finalizer(_) | AnySymbolId::TraitFinalizerRequirement(_) => {
            Some(Some(SyntaxKind::FinalizeKeyword))
        }
        AnySymbolId::Destructor(_) | AnySymbolId::TraitDestructorRequirement(_) => {
            Some(Some(SyntaxKind::DestructKeyword))
        }
        AnySymbolId::ScopeEnter(_)
        | AnySymbolId::TraitScopeEnterRequirement(_)
        | AnySymbolId::TraitScopeEnterFulfillment(_) => Some(Some(SyntaxKind::EnterKeyword)),
        AnySymbolId::ScopeExit(_)
        | AnySymbolId::TraitScopeExitRequirement(_)
        | AnySymbolId::TraitScopeExitFulfillment(_) => Some(Some(SyntaxKind::ExitKeyword)),
        _ => None,
    };

    if let Some(keyword) = lifecycle {
        let owner = context
            .enclosing_self_type_context(symbol)?
            .unwrap_or_else(|| panic!("condition lifecycle {symbol:?} retains its source/imported Self context"));

        let owner = match owner {
            SelfTypeContext::Implementation(implementation) => {
                let subject = context.implementation_subject_type(implementation)?;

                assert!(
                    !subject.diagnostics().has_errors(),
                    "checked lifecycle belongs to valid implementation {implementation:?}"
                );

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
            path.push(DiagnosticName::keyword(keyword));
        }

        return Ok(path);
    }

    let name = context
        .member_name(symbol)?
        .unwrap_or_else(|| panic!("checked named condition symbol {symbol:?} retains its name"));

    let key = context
        .symbol_key(symbol)?
        .expect("checked named condition symbol retains its key");

    Ok(diagnostic_symbol_path(key, name))
}

pub(crate) fn diagnostic_symbol_path(key: &SymbolKey, name: &SymbolName) -> Vec<DiagnosticName> {
    let mut path = Vec::new();
    let module = symbol_module_path(key);

    // The modules of the standard library already begin with the name of their package.
    if let SymbolKeyData::External(key) = key.data()
        && !module.is_some_and(|module| begins_with_package(module, key.package_identity()))
    {
        path.push(DiagnosticName::of(&key.package_identity()));
    }

    path.extend(module.map(DiagnosticName::of));
    path.push(DiagnosticName::of(name));

    path
}

fn begins_with_package(module: &bray_symbols::ModulePathKey, package: &bray_symbols::PackageIdentity) -> bool {
    let mut segments = module.segments();

    package.as_str().split('.').all(|component| segments.next() == Some(component))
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
        ExternalSymbolKeyData::Declaration { owner, .. } | ExternalSymbolKeyData::Synthesized { owner, .. } => {
            external_symbol_module_path(owner)
        }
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

    available.symbol_representation(definition).and_then(diagnostic_representation)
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
    Diagnostic::new(id, DiagnosticKind::CheckingEscapingStorageDependency, SeverityKind::Error)
        .with_primary_span(primary)
        .with_label(DiagnosticLabel::primary(
            DiagnosticLabelKind::EscapingStorageDependency,
            primary,
        ))
        .with_related_location(DiagnosticRelatedLocation::new(
            DiagnosticRelatedLocationKind::DependencyStorageOrigin,
            dependency,
        ))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::EscapingStorageDependencyResolution))
}

/// Attaches caller context to diagnostics that have no more specific source location.
pub(crate) fn anchor_diagnostics(
    diagnostics: &mut bray_diagnostics::DiagnosticBag,
    label: DiagnosticLabelKind,
    source: impl FnOnce() -> Option<SourceSpan>,
) {
    if !diagnostics.iter().any(|diagnostic| diagnostic.primary_span().is_none()) {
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

/// Reports that code uses a value of `ty`, whose parts contain ever larger versions of a type.
pub(crate) fn report_endless_type<C: crate::CheckerRequestContext + ?Sized>(
    request: crate::CheckerUnitView<'_, C>,
    ty: TypeId,
    diagnostics: &mut bray_diagnostics::DiagnosticBag,
) -> Result<(), CheckerQueryError<C::UpstreamError>> {
    let source = request.unit().key().source().syntax();
    let span = SourceSpan::new(source.source_id(), source.range());

    diagnostics.add(
        Diagnostic::new(
            diagnostic_id(diagnostics.len()),
            DiagnosticKind::CheckingEndlessType,
            SeverityKind::Error,
        )
        .with_primary_span(span)
        .with_label(DiagnosticLabel::primary(DiagnosticLabelKind::EndlessType, span))
        .with_arg(bray_diagnostics::DiagnosticArg::actual_type(diagnostic_type(
            request.context(),
            ty,
        )?))
        .with_note(DiagnosticNote::new(DiagnosticNoteKind::ContainSameOrSmallerTypes)),
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use bray_symbols::{ExternalSymbolKey, ModulePathKey, PackageIdentity, SymbolKey, SymbolKind, SymbolName};

    use super::diagnostic_symbol_path;

    #[test]
    fn imported_diagnostic_paths_include_the_defining_package() {
        let first = imported_type_path("first.package", &["shared"]);
        let second = imported_type_path("second.package", &["shared"]);

        assert_eq!(first, ["first.package", "shared", "Value"]);
        assert_eq!(second, ["second.package", "shared", "Value"]);
        assert_ne!(first, second);
    }

    #[test]
    fn imported_diagnostic_paths_name_a_package_once() {
        assert_eq!(imported_type_path("std", &["std", "channel"]), ["std.channel", "Value"]);
        assert_eq!(imported_type_path("std", &["standard"]), ["std", "standard", "Value"]);
    }

    fn imported_type_path(package: &str, module: &[&str]) -> Vec<bray_diagnostics::DiagnosticName> {
        let package =
            PackageIdentity::try_new(package).unwrap_or_else(|| panic!("test package identity must be valid"));

        let module =
            ModulePathKey::try_new(module.iter().copied()).unwrap_or_else(|_| panic!("test module path must be valid"));

        let module = ExternalSymbolKey::module(ExternalSymbolKey::package(package), module)
            .unwrap_or_else(|| panic!("test module key must be valid"));

        let name = SymbolName::try_new("Value").unwrap_or_else(|| panic!("test symbol name must be valid"));

        let declaration = ExternalSymbolKey::named(module, SymbolKind::Struct, name)
            .unwrap_or_else(|| panic!("test declaration key must be valid"));

        let name = SymbolName::try_new("Value").unwrap_or_else(|| panic!("test symbol name must be valid"));

        diagnostic_symbol_path(&SymbolKey::external(declaration), &name)
    }
}
