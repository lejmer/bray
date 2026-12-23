use bray_bound_tree::{BoundReferenceTarget, DeclaredValueTypeTerm};
use bray_diagnostics::{
    DiagnosticSelectionCandidate, DiagnosticSelectionCandidateIdentity, DiagnosticSelectionCandidateSignature,
};

use crate::selection::{SelectionCandidateKey, SelectionCandidateSignature, SelectionFailureCandidate};
use crate::{CheckerRequestContext, CheckerUnitView};

pub(super) fn diagnostic_candidate<C>(
    request: CheckerUnitView<'_, C>,
    candidate: &SelectionFailureCandidate,
) -> Result<DiagnosticSelectionCandidate, crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let identity = diagnostic_candidate_identity(request, candidate.key())?;

    let signature = match candidate.signature() {
        SelectionCandidateSignature::Callable { callable_type, result_type } => {
            let callable = request.semantic_values().type_data(*callable_type);

            let bray_symbols::TypeData::Callable(callable) = callable else {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in diagnostic_candidate"
                );
            };

            DiagnosticSelectionCandidateSignature::Callable {
                parameter_types: callable
                    .parameters()
                    .iter()
                    .map(|parameter| crate::diagnostic::diagnostic_type(request.context(), parameter.ty()))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice(),
                result_type: crate::diagnostic::diagnostic_type(request.context(), *result_type)?,
            }
        }
        SelectionCandidateSignature::Operation { operand_types, result_type } => {
            DiagnosticSelectionCandidateSignature::Operation {
                operand_types: operand_types
                    .iter()
                    .copied()
                    .map(|ty| crate::diagnostic::diagnostic_type(request.context(), ty))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice(),
                result_type: result_type
                    .map(|ty| crate::diagnostic::diagnostic_type(request.context(), ty))
                    .transpose()?,
            }
        }
        SelectionCandidateSignature::Iteration { source_type, cursor_type, element_type } => {
            DiagnosticSelectionCandidateSignature::Iteration {
                source_type: crate::diagnostic::diagnostic_type(request.context(), *source_type)?,
                cursor_type: crate::diagnostic::diagnostic_type(request.context(), *cursor_type)?,
                element_type: crate::diagnostic::diagnostic_type(request.context(), *element_type)?,
            }
        }
    };

    Ok(DiagnosticSelectionCandidate::new(identity, signature))
}

fn diagnostic_candidate_identity<C>(
    request: CheckerUnitView<'_, C>,
    key: &SelectionCandidateKey,
) -> Result<DiagnosticSelectionCandidateIdentity, crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let identity = match key {
        SelectionCandidateKey::BuiltIn => DiagnosticSelectionCandidateIdentity::BuiltIn,
        SelectionCandidateKey::Symbol(key) => {
            let identity = bray_symbols::diagnostic_symbol_identity(key);

            match request.symbols().symbol_for_key(key) {
                Some(symbol) => match diagnostic_member_name(request, symbol)? {
                    Some(name) => DiagnosticSelectionCandidateIdentity::NamedDeclaration { identity, name },
                    None => DiagnosticSelectionCandidateIdentity::Declaration(identity),
                },
                None => DiagnosticSelectionCandidateIdentity::Declaration(identity),
            }
        }
        SelectionCandidateKey::Iteration { iterable, iterator } => DiagnosticSelectionCandidateIdentity::Iteration {
            iterable: bray_symbols::diagnostic_symbol_identity(iterable),
            iterator: bray_symbols::diagnostic_symbol_identity(iterator),
        },
        SelectionCandidateKey::Value(DeclaredValueTypeTerm::Expression(_)) => {
            DiagnosticSelectionCandidateIdentity::ExpressionValue
        }
        SelectionCandidateKey::Value(
            DeclaredValueTypeTerm::BoxStoragePolicy(_)
            | DeclaredValueTypeTerm::ConstantResult
            | DeclaredValueTypeTerm::Value(BoundReferenceTarget::Entry(_)),
        ) => {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in diagnostic_candidate_identity"
            );
        }
        SelectionCandidateKey::Value(DeclaredValueTypeTerm::Pattern(_)) => {
            DiagnosticSelectionCandidateIdentity::PatternValue
        }
        SelectionCandidateKey::Value(DeclaredValueTypeTerm::Value(BoundReferenceTarget::Local(_))) => {
            DiagnosticSelectionCandidateIdentity::LocalValue
        }
        SelectionCandidateKey::Value(DeclaredValueTypeTerm::Value(BoundReferenceTarget::Surface(symbol))) => {
            let Some(key) = request.symbols().symbol_key(*symbol) else {
                panic!(
                    "Canonical semantic value construction or lookup failed without an available store cause. in diagnostic_candidate_identity"
                );
            };

            let identity = bray_symbols::diagnostic_symbol_identity(key);

            match diagnostic_member_name(request, *symbol)? {
                Some(name) => DiagnosticSelectionCandidateIdentity::NamedSurfaceValue { identity, name },
                None => DiagnosticSelectionCandidateIdentity::SurfaceValue(identity),
            }
        }
    };

    Ok(identity)
}

fn diagnostic_member_name<C>(
    request: CheckerUnitView<'_, C>,
    symbol: bray_symbols::AnySymbolId,
) -> Result<Option<bray_diagnostics::DiagnosticName>, crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    match request.member_name(symbol) {
        Ok(name) => Ok(name.map(bray_diagnostics::DiagnosticName::of)),
        Err(crate::CheckerQueryError::Cancelled) => Ok(None),
        Err(crate::CheckerQueryError::Upstream(error)) => Err(crate::CheckerQueryError::Upstream(error)),
    }
}

pub(super) fn selection_candidate_locations<C>(
    request: CheckerUnitView<'_, C>,
    candidates: &[SelectionFailureCandidate],
    primary: bray_source::SourceSpan,
) -> Result<Vec<bray_source::SourceSpan>, crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let mut locations = std::collections::BTreeSet::new();

    for candidate in candidates {
        candidate_source_locations(request, candidate.key(), &mut locations)?;
    }

    locations.remove(&primary);

    Ok(locations.into_iter().collect())
}

fn candidate_source_locations<C>(
    request: CheckerUnitView<'_, C>,
    key: &SelectionCandidateKey,
    locations: &mut std::collections::BTreeSet<bray_source::SourceSpan>,
) -> Result<(), crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    match key {
        SelectionCandidateKey::BuiltIn => {}
        SelectionCandidateKey::Symbol(key) => {
            add_symbol_key_location(request, key, locations)?;
        }
        SelectionCandidateKey::Iteration { iterable, iterator } => {
            add_symbol_key_location(request, iterable, locations)?;
            add_symbol_key_location(request, iterator, locations)?;
        }
        SelectionCandidateKey::Value(DeclaredValueTypeTerm::Expression(expression)) => {
            let Some(expression) = request.view().expression(*expression) else {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in candidate_source_locations"
                );
            };

            locations.insert(request.source(expression.origin().source_anchor()).span());
        }
        SelectionCandidateKey::Value(
            DeclaredValueTypeTerm::BoxStoragePolicy(_)
            | DeclaredValueTypeTerm::ConstantResult
            | DeclaredValueTypeTerm::Value(BoundReferenceTarget::Entry(_)),
        ) => {
            panic!(
                "Semantic-selection inputs do not describe the requested bound unit or operation category. in candidate_source_locations"
            );
        }
        SelectionCandidateKey::Value(DeclaredValueTypeTerm::Pattern(pattern)) => {
            let Some(pattern) = request.view().pattern(*pattern) else {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in candidate_source_locations"
                );
            };

            locations.insert(request.source(pattern.origin().source_anchor()).span());
        }
        SelectionCandidateKey::Value(DeclaredValueTypeTerm::Value(BoundReferenceTarget::Local(symbol))) => {
            let Some(anchor) = request.unit().local_symbols().syntax_anchor(*symbol) else {
                panic!(
                    "Semantic-selection inputs do not describe the requested bound unit or operation category. in candidate_source_locations"
                );
            };

            locations.insert(request.source_syntax(anchor).span());
        }
        SelectionCandidateKey::Value(DeclaredValueTypeTerm::Value(BoundReferenceTarget::Surface(symbol))) => {
            if let Some(anchor) = request.symbols().declaration_syntax_anchor(*symbol) {
                locations.insert(request.source_syntax(anchor).span());
            }
        }
    }

    Ok(())
}

fn add_symbol_key_location<C>(
    request: CheckerUnitView<'_, C>,
    key: &bray_symbols::SymbolKey,
    locations: &mut std::collections::BTreeSet<bray_source::SourceSpan>,
) -> Result<(), crate::CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(symbol) = request.symbols().symbol_for_key(key) else {
        return Ok(());
    };

    let Some(anchor) = request.symbols().declaration_syntax_anchor(symbol) else {
        return Ok(());
    };

    locations.insert(request.source_syntax(anchor).span());

    Ok(())
}
