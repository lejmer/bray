use std::sync::Arc;

use bray_diagnostics::{DiagnosticImplementationFamily, DiagnosticImplementationFamilySubject};
use bray_symbols::{
    AnySymbolId, BorrowKind, ImportedSymbolSkeleton, NamedTypeSymbolId, SemanticValueStore, SymbolGraph, TraitSymbolId,
    TypeData, TypeId,
};
use bray_syntax::{PathSyntax, TypeExpressionSyntax};

use crate::compilation::diagnostics::symbol_diagnostic_identity;
use crate::fact::FactQueryError;

/// The subject shared by an implementation overload family: a named type, or a type form around named types. A
/// named type is identified by its declaration, so the family covers every generic instance of it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum ImplementationFamilySubject {
    Named(NamedTypeSymbolId),
    Borrow(BorrowKind, Arc<ImplementationFamilySubject>),
    Nullable(Arc<ImplementationFamilySubject>),
    Tuple(Arc<[ImplementationFamilySubject]>),
    Array(Arc<ImplementationFamilySubject>),
    Slice(Arc<ImplementationFamilySubject>),
    OwnedIndirection(Arc<ImplementationFamilySubject>),
    Generator(Arc<ImplementationFamilySubject>),
    TraitView(TraitSymbolId),
}

/// Why an overload header's subject names no family subject.
pub(super) enum FamilyHeaderProblem {
    /// A path resolves to a declaration that is not a named type.
    SubjectKind(PathSyntax, AnySymbolId),
    /// The subject uses a form that can't name a family subject, or gives a named type generic arguments.
    Form,
    /// A path doesn't resolve, and binding already reported it.
    Unresolved,
}

impl ImplementationFamilySubject {
    /// Returns the family subject of an implementation's subject type, or `None` when a part isn't a named type.
    pub(super) fn from_type(subject: TypeId, values: &SemanticValueStore) -> Option<Self> {
        let nested = |ty: TypeId| Self::from_type(ty, values).map(Arc::new);

        Some(match values.type_data(subject) {
            TypeData::Named { definition, .. } => Self::Named(*definition),
            TypeData::Borrow { kind, target } => Self::Borrow(*kind, nested(*target)?),
            TypeData::Nullable(target) => Self::Nullable(nested(*target)?),
            TypeData::Tuple(elements) => Self::Tuple(
                elements
                    .iter()
                    .map(|element| Self::from_type(*element, values))
                    .collect::<Option<Arc<[_]>>>()?,
            ),
            TypeData::Array { element, .. } => Self::Array(nested(*element)?),
            TypeData::Slice(element) => Self::Slice(nested(*element)?),
            TypeData::OwnedIndirection { target, .. } => Self::OwnedIndirection(nested(*target)?),
            TypeData::Generator(element) => Self::Generator(nested(*element)?),
            TypeData::TraitView(application) => {
                Self::TraitView(values.trait_application_data(*application).definition())
            }
            _ => return None,
        })
    }

    /// Builds the family subject an overload header writes, resolving each path through `resolve`.
    pub(super) fn from_header_syntax(
        syntax: &TypeExpressionSyntax,
        resolve: &mut dyn FnMut(&PathSyntax) -> Result<Option<AnySymbolId>, FactQueryError>,
    ) -> Result<Result<Self, FamilyHeaderProblem>, FactQueryError> {
        let children = syntax.type_expressions().collect::<Vec<_>>();

        if syntax.generic_argument_lists().next().is_some()
            || syntax.func_keyword().is_some()
            || syntax.unit_keyword().is_some()
            || syntax.self_keyword().is_some()
            || syntax.dot_token().is_some()
        {
            return Ok(Err(FamilyHeaderProblem::Form));
        }

        if let Some(path) = syntax.path() {
            return Ok(match resolve(&path)? {
                Some(AnySymbolId::Struct(subject)) => Ok(Self::Named(subject.into())),
                Some(AnySymbolId::Union(subject)) => Ok(Self::Named(subject.into())),
                Some(symbol) => Err(FamilyHeaderProblem::SubjectKind(path, symbol)),
                None => Err(FamilyHeaderProblem::Unresolved),
            });
        }

        if syntax.view_keyword().is_some() {
            let Some(application) = syntax.trait_applications().next() else {
                return Ok(Err(FamilyHeaderProblem::Form));
            };

            let path = application.path();

            return Ok(match resolve(&path)? {
                Some(AnySymbolId::Trait(definition)) => Ok(Self::TraitView(definition)),
                Some(symbol) => Err(FamilyHeaderProblem::SubjectKind(path, symbol)),
                None => Err(FamilyHeaderProblem::Unresolved),
            });
        }

        if syntax.ampersand_token().is_some() {
            let kind = if syntax.mut_token().is_some() {
                BorrowKind::Mutable
            } else {
                BorrowKind::Shared
            };

            return Ok(Self::header_child(&children, 0, resolve)?.map(|target| Self::Borrow(kind, target)));
        }

        if syntax.question_token().is_some() {
            return Ok(Self::header_child(&children, 0, resolve)?.map(Self::Nullable));
        }

        if syntax.box_keyword().is_some() {
            return Ok(
                Self::header_child(&children, children.len().saturating_sub(1), resolve)?.map(Self::OwnedIndirection)
            );
        }

        if syntax.open_bracket_token().is_some() {
            let constructor = if syntax.semicolon_token().is_some() {
                Self::Array
            } else {
                Self::Slice
            };

            return Ok(Self::header_child(&children, 0, resolve)?.map(constructor));
        }

        if syntax.open_paren_token().is_some() && syntax.comma_token().is_none() {
            return Ok(match Self::header_child(&children, 0, resolve)? {
                Ok(inner) => Ok(Arc::unwrap_or_clone(inner)),
                Err(problem) => Err(problem),
            });
        }

        if syntax.open_paren_token().is_some() {
            let mut elements = Vec::with_capacity(children.len());

            for child in &children {
                match Self::from_header_syntax(child, resolve)? {
                    Ok(element) => elements.push(element),
                    Err(problem) => return Ok(Err(problem)),
                }
            }

            return Ok(Ok(Self::Tuple(Arc::from(elements))));
        }

        Ok(Err(FamilyHeaderProblem::Form))
    }

    fn header_child(
        children: &[TypeExpressionSyntax],
        index: usize,
        resolve: &mut dyn FnMut(&PathSyntax) -> Result<Option<AnySymbolId>, FactQueryError>,
    ) -> Result<Result<Arc<Self>, FamilyHeaderProblem>, FactQueryError> {
        let Some(child) = children.get(index) else {
            return Ok(Err(FamilyHeaderProblem::Form));
        };

        Ok(Self::from_header_syntax(child, resolve)?.map(Arc::new))
    }

    fn diagnostic(
        &self,
        symbols: &SymbolGraph,
        imported: Option<&ImportedSymbolSkeleton>,
    ) -> Result<DiagnosticImplementationFamilySubject, FactQueryError> {
        let nested = |subject: &Self| subject.diagnostic(symbols, imported).map(Box::new);

        Ok(match self {
            Self::Named(subject) => DiagnosticImplementationFamilySubject::Named(symbol_diagnostic_identity(
                symbols,
                imported,
                named_type_symbol(*subject),
            )?),
            Self::Borrow(kind, subject) => DiagnosticImplementationFamilySubject::Borrowed {
                kind: bray_checker::diagnostic_borrow_kind(*kind),
                subject: nested(subject)?,
            },
            Self::Nullable(subject) => DiagnosticImplementationFamilySubject::Nullable(nested(subject)?),
            Self::Tuple(elements) => DiagnosticImplementationFamilySubject::Tuple(
                elements
                    .iter()
                    .map(|element| element.diagnostic(symbols, imported))
                    .collect::<Result<_, _>>()?,
            ),
            Self::Array(element) => DiagnosticImplementationFamilySubject::Array(nested(element)?),
            Self::Slice(element) => DiagnosticImplementationFamilySubject::Slice(nested(element)?),
            Self::OwnedIndirection(target) => DiagnosticImplementationFamilySubject::OwnedIndirection(nested(target)?),
            Self::Generator(element) => DiagnosticImplementationFamilySubject::Generator(nested(element)?),
            Self::TraitView(definition) => DiagnosticImplementationFamilySubject::TraitView(
                symbol_diagnostic_identity(symbols, imported, (*definition).into())?,
            ),
        })
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ImplementationFamilyKey {
    subject: ImplementationFamilySubject,
    trait_definition: TraitSymbolId,
}

impl ImplementationFamilyKey {
    pub(super) const fn new(subject: ImplementationFamilySubject, trait_definition: TraitSymbolId) -> Self {
        Self { subject, trait_definition }
    }

    pub(super) fn diagnostic(
        &self,
        symbols: &SymbolGraph,
        imported: Option<&ImportedSymbolSkeleton>,
    ) -> Result<DiagnosticImplementationFamily, FactQueryError> {
        Ok(DiagnosticImplementationFamily::new(
            self.subject.diagnostic(symbols, imported)?,
            symbol_diagnostic_identity(symbols, imported, self.trait_definition.into())?,
        ))
    }
}

const fn named_type_symbol(subject: NamedTypeSymbolId) -> AnySymbolId {
    match subject {
        NamedTypeSymbolId::Struct(subject) => AnySymbolId::Struct(subject),
        NamedTypeSymbolId::Union(subject) => AnySymbolId::Union(subject),
    }
}
