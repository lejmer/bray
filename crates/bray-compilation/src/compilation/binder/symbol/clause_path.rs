use std::sync::Arc;

use bray_binder::{AccessPathClauses, ClauseBound, ClausePath, ClauseStep, SymbolQueryProvider};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::{Diagnostic, DiagnosticBag};
use bray_symbols::{
    AccessClauses, AccessPath, AccessPathRoot, AccessPathStep, AnySymbolId, BorrowKind, CallableSignatureTemplate,
    CallableTypeData, GenericArgument, GenericArgumentTemplate, GenericSubstitutionId, ImplementationSubjectQuery,
    Isolation, MemberLookupResult, NamedTypeSymbolId, ReceiverMode, ReceiverParameterSignature, SelfTypeContext,
    SemanticValueStore, StructFieldTypeQuery, StructSymbolId, SymbolOrdinal, SymbolQueryRequest, TypeData,
    TypeExpressionTemplate,
};

use super::super::context::CompilationBindingContext;
use super::binding::binder_error;
use crate::compilation::binder::BindingQueryResult;
use crate::compilation::foreign::compiler_known_representation;
use crate::compilation::operation::target_selection_error;

/// What a step can do with a value of a type.
enum Shape {
    Borrow(BorrowKind, TypeExpressionTemplate),
    Box(TypeExpressionTemplate),
    /// A raw pointer, with the type of its target when the step knows it.
    RawPointer(Option<TypeExpressionTemplate>),
    /// A struct, with the arguments of its generic parameters when they are known types.
    Struct(StructSymbolId, Option<GenericSubstitutionId>),
    Tuple(Vec<TypeExpressionTemplate>),
    /// An array or a slice, with the type of its elements.
    Elements(TypeExpressionTemplate),
    /// `usize`, the type of an index.
    Index,
    Other,
}

/// Resolves the steps of a clause entry with the types of the declaration's inputs. The error reports a step that
/// doesn't apply to the value before it.
pub(super) fn resolve_clause_path(
    context: &CompilationBindingContext<'_>,
    inputs: &ClauseInputs,
    entry: &ClausePath,
) -> BindingQueryResult<Result<AccessPath, Diagnostic>> {
    Ok(walk(context, inputs, entry)?.map(|(path, _)| path))
}

/// The inputs that the entries of a callable's clauses can name.
#[derive(Clone, Debug)]
pub(in crate::compilation) struct ClauseInputs {
    receiver: Option<ReceiverParameterSignature>,
    parameters: Vec<TypeExpressionTemplate>,
}

impl ClauseInputs {
    /// Returns the inputs of a declaration.
    pub(in crate::compilation) fn of_signature(
        signature: &CallableSignatureTemplate,
        values: &SemanticValueStore,
    ) -> Self {
        Self {
            receiver: signature.receiver(),
            parameters: signature
                .parameter_type_templates(values)
                .unwrap_or_else(|error| panic!("a bound signature names its parameter types: {error:?}")),
        }
    }

    /// Returns the inputs of a lambda or a callable type.
    pub(in crate::compilation) fn of_type(callable: &CallableTypeData) -> Self {
        Self {
            receiver: None,
            parameters: callable
                .parameters()
                .iter()
                .map(|parameter| TypeExpressionTemplate::Resolved(parameter.ty()))
                .collect(),
        }
    }

    /// Returns the receiver, when there is one.
    pub(in crate::compilation) const fn receiver(&self) -> Option<&ReceiverParameterSignature> {
        self.receiver.as_ref()
    }

    /// Returns the types of the parameters, in order.
    pub(in crate::compilation) fn parameters(&self) -> &[TypeExpressionTemplate] {
        &self.parameters
    }

    /// Returns the position of the first parameter among the inputs, which a receiver comes before.
    pub(in crate::compilation) fn first_parameter(&self) -> u32 {
        u32::from(self.receiver.is_some())
    }
}

/// Resolves the clauses of a declaration, a lambda or a callable type with the types of its inputs. Entries that don't
/// name anything are reported and left out.
pub(super) fn resolve_access_clauses(
    context: &CompilationBindingContext<'_>,
    inputs: &ClauseInputs,
    clauses: &AccessPathClauses,
    diagnostics: &mut DiagnosticBag,
) -> BindingQueryResult<AccessClauses> {
    let mut resolve = |entries: &Option<Arc<[ClausePath]>>| -> BindingQueryResult<_> {
        let Some(entries) = entries else {
            return Ok(None);
        };

        let mut resolved = Vec::with_capacity(entries.len());

        for entry in entries.iter() {
            match resolve_clause_path(context, inputs, entry)? {
                Ok(path) => resolved.push(path),
                Err(diagnostic) => diagnostics.add(diagnostic),
            }
        }

        Ok(Some(resolved.into()))
    };

    let borrows = resolve(&clauses.borrows)?;
    let writes = resolve(&clauses.writes)?;
    let mut isolated = Vec::with_capacity(clauses.isolated.len());

    for (storage, from) in clauses.isolated.iter() {
        match (
            resolve_clause_path(context, inputs, storage)?,
            resolve_clause_path(context, inputs, from)?,
        ) {
            (Ok(storage), Ok(from)) => isolated.push(Isolation::new(storage, from)),
            (storage, from) => diagnostics.add_range(storage.err().into_iter().chain(from.err())),
        }
    }

    Ok(AccessClauses::new(borrows, writes, isolated))
}

/// The borrows on the way from the root of an entry to what it names.
#[derive(Default)]
struct Way {
    /// The kind of the borrow that the call is lent for the root, or of the first borrow on the way after it, when there
    /// is one.
    lent: Option<BorrowKind>,
    /// Whether a shared borrow lies on the way, so nothing behind it can be borrowed mutably.
    shared: bool,
}

impl Way {
    fn pass(&mut self, kind: BorrowKind) {
        self.lent = self.lent.or(Some(kind));
        self.shared = self.shared || kind == BorrowKind::Shared;
    }
}

/// Returns the path that an entry names, with the type of the value that it reaches.
///
/// A borrow parameter named alone is the borrow that the call is lent, so the path borrows the parameter with that
/// borrow's kind. An entry that borrows mutably behind a shared borrow, or borrows storage that the call owns, is an
/// error.
fn walk(
    context: &CompilationBindingContext<'_>,
    inputs: &ClauseInputs,
    entry: &ClausePath,
) -> BindingQueryResult<Result<(AccessPath, Option<TypeExpressionTemplate>), Diagnostic>> {
    let mut way = Way::default();

    let mut ty = match entry.root() {
        AccessPathRoot::Receiver => inputs.receiver.as_ref().map(|receiver| {
            match receiver.mode() {
                ReceiverMode::Shared => way.pass(BorrowKind::Shared),
                ReceiverMode::Mutable => way.pass(BorrowKind::Mutable),
                ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => {}
            }

            TypeExpressionTemplate::Resolved(receiver.ty())
        }),
        AccessPathRoot::Parameter(position) => inputs
            .parameters
            .get(usize::try_from(position.raw()).expect("a position fits"))
            .cloned(),
        AccessPathRoot::External => None,
    };

    let parameter_borrow = match (entry.root(), &ty) {
        (AccessPathRoot::Parameter(_), Some(ty)) => match shape(context, ty)? {
            Shape::Borrow(kind, _) => Some(kind),
            _ => None,
        },
        _ => None,
    };

    let mut steps = Vec::with_capacity(entry.steps().len());

    for step in entry.steps() {
        let Some(current) = ty.take() else {
            return Ok(Err(entry.unsupported()));
        };

        let (resolved, next) = match step {
            ClauseStep::Field(name) => {
                let Shape::Struct(owner, arguments) = projected(context, current, &mut way)? else {
                    return Ok(Err(name.unknown()));
                };

                let MemberLookupResult::Found(AnySymbolId::StructField(field)) =
                    context.lookup_member(AnySymbolId::Struct(owner), name.name())?
                else {
                    return Ok(Err(name.unknown()));
                };

                let field_ty = context.resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(field))?;

                // The field of a generic struct has the type that the struct's arguments give it.
                let field_ty = match (field_ty.value(), arguments) {
                    (TypeExpressionTemplate::Resolved(ty), Some(arguments)) => TypeExpressionTemplate::Resolved(
                        context
                            .semantic_values
                            .substitute_type(*ty, arguments)
                            .unwrap_or_else(|error| panic!("a field type takes its struct's arguments: {error:?}")),
                    ),
                    (field_ty, _) => field_ty.clone(),
                };

                (AccessPathStep::Field(field), Some(field_ty))
            }
            ClauseStep::TupleElement(index) => {
                let Shape::Tuple(elements) = projected(context, current, &mut way)? else {
                    return Ok(Err(entry.unsupported()));
                };

                let Some(element) = usize::try_from(*index).ok().and_then(|index| elements.get(index)) else {
                    return Ok(Err(entry.unsupported()));
                };

                (AccessPathStep::TupleElement(SymbolOrdinal::new(*index)), Some(element.clone()))
            }
            ClauseStep::Target(selector) => match shape(context, &current)? {
                Shape::Borrow(kind, target) => {
                    way.pass(kind);

                    (AccessPathStep::Target, Some(target))
                }
                Shape::Box(target) => (AccessPathStep::Target, Some(target)),
                Shape::RawPointer(target) => (AccessPathStep::Target, target),
                _ => {
                    return Ok(Err(match current {
                        TypeExpressionTemplate::Resolved(ty) => {
                            target_selection_error(context, selector.span(), ty).map_err(binder_error)?
                        }
                        _ => entry.unsupported(),
                    }));
                }
            },
            ClauseStep::Element(index) => {
                if let Err(diagnostic) = check_bound(context, inputs, Some(index))? {
                    return Ok(Err(diagnostic));
                }

                match indexed(context, current, &mut way)? {
                    Some(element) => (AccessPathStep::Element, element),
                    None => return Ok(Err(entry.unsupported())),
                }
            }
            ClauseStep::Range(start, end) => {
                for bound in [start, end] {
                    if let Err(diagnostic) = check_bound(context, inputs, bound.as_ref())? {
                        return Ok(Err(diagnostic));
                    }
                }

                match indexed(context, current, &mut way)? {
                    Some(element) => (
                        AccessPathStep::Range,
                        element.map(|element| TypeExpressionTemplate::Slice(element.into())),
                    ),
                    None => return Ok(Err(entry.unsupported())),
                }
            }
        };

        steps.push(resolved);
        ty = next;
    }

    let path = AccessPath::new(entry.root(), steps);

    let path = match (entry.borrow(), parameter_borrow) {
        (Some(BorrowKind::Mutable), _) if way.shared || parameter_borrow == Some(BorrowKind::Shared) => {
            return Ok(Err(entry.mutable_through_shared()));
        }
        (Some(_), None) if way.lent.is_none() => return Ok(Err(entry.owned_input())),
        (Some(kind), _) => path.borrowed(kind),
        (None, Some(kind)) if path.steps().is_empty() => path.borrowed(kind),
        (None, _) => path,
    };

    Ok(Ok((path, ty)))
}

/// Checks that an index or a bound is an integer literal or a path to a `usize` value.
fn check_bound(
    context: &CompilationBindingContext<'_>,
    inputs: &ClauseInputs,
    bound: Option<&ClauseBound>,
) -> BindingQueryResult<Result<(), Diagnostic>> {
    let Some(ClauseBound::Path(path)) = bound else {
        return Ok(Ok(()));
    };

    Ok(match walk(context, inputs, path)? {
        Ok((_, Some(ty))) if matches!(shape(context, &ty)?, Shape::Index) => Ok(()),
        Ok(_) => Err(path.unsupported()),
        Err(diagnostic) => Err(diagnostic),
    })
}

/// Returns the type of the elements that an index or a range selects on a value of a type, or nothing when it has
/// none. A borrow and a box select on their targets. The inner `Option` is empty when the type of the elements is
/// unknown.
fn indexed(
    context: &CompilationBindingContext<'_>,
    ty: TypeExpressionTemplate,
    way: &mut Way,
) -> BindingQueryResult<Option<Option<TypeExpressionTemplate>>> {
    Ok(match projected(context, ty, way)? {
        Shape::Elements(element) => Some(Some(element)),
        Shape::RawPointer(element) => Some(element),
        _ => None,
    })
}

/// Returns the shape of a value that a field, a tuple element, an index or a range selects on. A borrow and a box
/// select on their targets, and a raw pointer doesn't.
fn projected(
    context: &CompilationBindingContext<'_>,
    mut ty: TypeExpressionTemplate,
    way: &mut Way,
) -> BindingQueryResult<Shape> {
    loop {
        match shape(context, &ty)? {
            Shape::Borrow(kind, target) => {
                way.pass(kind);
                ty = target;
            }
            Shape::Box(target) => ty = target,
            shape => return Ok(shape),
        }
    }
}

fn shape(context: &CompilationBindingContext<'_>, ty: &TypeExpressionTemplate) -> BindingQueryResult<Shape> {
    Ok(match ty {
        TypeExpressionTemplate::Borrow { kind, target } => Shape::Borrow(*kind, (**target).clone()),
        TypeExpressionTemplate::OwnedIndirection { target, .. } => Shape::Box((**target).clone()),
        TypeExpressionTemplate::Tuple(elements) => Shape::Tuple(elements.to_vec()),
        TypeExpressionTemplate::Array { element, .. }
        | TypeExpressionTemplate::FlexibleArray(element)
        | TypeExpressionTemplate::Slice(element) => Shape::Elements((**element).clone()),
        TypeExpressionTemplate::Named { definition, arguments, .. } => {
            let first = arguments.first().and_then(|argument| match argument {
                GenericArgumentTemplate::Type(ty) => Some(ty.clone()),
                GenericArgumentTemplate::Resolved(GenericArgument::Type(ty)) => {
                    Some(TypeExpressionTemplate::Resolved(*ty))
                }
                _ => None,
            });

            named(context, *definition, first, None)
        }
        TypeExpressionTemplate::Resolved(ty) => {
            let resolved = TypeExpressionTemplate::Resolved;

            match context.semantic_values.type_data(*ty) {
                TypeData::Borrow { kind, target } => Shape::Borrow(*kind, resolved(*target)),
                TypeData::OwnedIndirection { target, .. } => Shape::Box(resolved(*target)),
                TypeData::Tuple(elements) => Shape::Tuple(elements.iter().copied().map(resolved).collect()),
                TypeData::Array { element, .. } | TypeData::FlexibleArray(element) | TypeData::Slice(element) => {
                    Shape::Elements(resolved(*element))
                }
                TypeData::Named { definition, substitution } => {
                    let first = context
                        .semantic_values
                        .generic_substitution_data(*substitution)
                        .bindings()
                        .first()
                        .and_then(|binding| match binding.argument() {
                            GenericArgument::Type(ty) => Some(resolved(ty)),
                            GenericArgument::Constant(_) => None,
                        });

                    named(context, *definition, first, Some(*substitution))
                }
                TypeData::ContextualSelf(SelfTypeContext::NamedType(NamedTypeSymbolId::Struct(owner))) => {
                    Shape::Struct(*owner, None)
                }
                TypeData::ContextualSelf(SelfTypeContext::Implementation(implementation)) => {
                    let subject = context
                        .resolve_symbol_query(SymbolQueryRequest::<ImplementationSubjectQuery>::new(*implementation))?;

                    shape(context, subject.value().ty())?
                }
                _ => Shape::Other,
            }
        }
        _ => Shape::Other,
    })
}

/// Returns the shape of a value of a named type, where `first` is its first type argument and `arguments` are all of its
/// arguments when they are known types.
fn named(
    context: &CompilationBindingContext<'_>,
    definition: NamedTypeSymbolId,
    first: Option<TypeExpressionTemplate>,
    arguments: Option<GenericSubstitutionId>,
) -> Shape {
    match (definition, compiler_known_representation(context.compilation(), definition)) {
        (_, Some(RepresentationRole::RawPointer)) => Shape::RawPointer(first),
        (_, Some(RepresentationRole::ScalarUsize)) => Shape::Index,
        (NamedTypeSymbolId::Struct(owner), None) => Shape::Struct(owner, arguments),
        _ => Shape::Other,
    }
}
