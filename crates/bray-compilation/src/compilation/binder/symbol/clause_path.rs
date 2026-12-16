use bray_binder::{ClauseBound, ClausePath, ClauseStep, SymbolQueryProvider};
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::Diagnostic;
use bray_symbols::{
    AccessPath, AccessPathRoot, AccessPathStep, AnySymbolId, CallableSignatureTemplate, GenericArgument,
    GenericArgumentTemplate, ImplementationSubjectQuery, MemberLookupResult, NamedTypeSymbolId, SelfTypeContext,
    StructFieldTypeQuery, StructSymbolId, SymbolOrdinal, SymbolQueryRequest, TypeData, TypeExpressionTemplate,
};

use super::super::context::CompilationBindingContext;
use super::binding::binder_error;
use crate::compilation::binder::BindingQueryResult;
use crate::compilation::foreign::compiler_known_representation;
use crate::compilation::operation::target_selection_error;

/// What a step can do with a value of a type.
enum Shape {
    Borrow(TypeExpressionTemplate),
    Box(TypeExpressionTemplate),
    /// A raw pointer, with the type of its target when the step knows it.
    RawPointer(Option<TypeExpressionTemplate>),
    Struct(StructSymbolId),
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
    signature: &CallableSignatureTemplate,
    entry: &ClausePath,
) -> BindingQueryResult<Result<AccessPath, Diagnostic>> {
    Ok(walk(context, signature, entry)?.map(|(path, _)| path))
}

/// Returns the path that an entry names, with the type of the value that it reaches.
fn walk(
    context: &CompilationBindingContext<'_>,
    signature: &CallableSignatureTemplate,
    entry: &ClausePath,
) -> BindingQueryResult<Result<(AccessPath, Option<TypeExpressionTemplate>), Diagnostic>> {
    let mut ty = match entry.root() {
        AccessPathRoot::Receiver => signature
            .receiver()
            .map(|receiver| TypeExpressionTemplate::Resolved(receiver.ty())),
        AccessPathRoot::Parameter(position) => signature
            .parameter_type_templates(context.semantic_values)
            .unwrap_or_else(|error| panic!("a bound signature names its parameter types: {error:?}"))
            .get(usize::try_from(position.raw()).expect("a position fits"))
            .cloned(),
        AccessPathRoot::External => None,
    };

    let mut steps = Vec::with_capacity(entry.steps().len());

    for step in entry.steps() {
        let Some(current) = ty.take() else {
            return Ok(Err(entry.unsupported()));
        };

        let (resolved, next) = match step {
            ClauseStep::Field(name) => {
                let Shape::Struct(owner) = projected(context, current)? else {
                    return Ok(Err(name.unknown()));
                };

                let MemberLookupResult::Found(AnySymbolId::StructField(field)) =
                    context.lookup_member(AnySymbolId::Struct(owner), name.name())?
                else {
                    return Ok(Err(name.unknown()));
                };

                let field_ty = context.resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(field))?;

                (AccessPathStep::Field(field), Some(field_ty.value().clone()))
            }
            ClauseStep::TupleElement(index) => {
                let Shape::Tuple(elements) = projected(context, current)? else {
                    return Ok(Err(entry.unsupported()));
                };

                let Some(element) = usize::try_from(*index).ok().and_then(|index| elements.get(index)) else {
                    return Ok(Err(entry.unsupported()));
                };

                (AccessPathStep::TupleElement(SymbolOrdinal::new(*index)), Some(element.clone()))
            }
            ClauseStep::Target(selector) => match shape(context, &current)? {
                Shape::Borrow(target) | Shape::Box(target) => (AccessPathStep::Target, Some(target)),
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
                if let Err(diagnostic) = check_bound(context, signature, Some(index))? {
                    return Ok(Err(diagnostic));
                }

                match indexed(context, current)? {
                    Some(element) => (AccessPathStep::Element, element),
                    None => return Ok(Err(entry.unsupported())),
                }
            }
            ClauseStep::Range(start, end) => {
                for bound in [start, end] {
                    if let Err(diagnostic) = check_bound(context, signature, bound.as_ref())? {
                        return Ok(Err(diagnostic));
                    }
                }

                match indexed(context, current)? {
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

    Ok(Ok((AccessPath::new(entry.root(), steps), ty)))
}

/// Checks that an index or a bound is an integer literal or a path to a `usize` value.
fn check_bound(
    context: &CompilationBindingContext<'_>,
    signature: &CallableSignatureTemplate,
    bound: Option<&ClauseBound>,
) -> BindingQueryResult<Result<(), Diagnostic>> {
    let Some(ClauseBound::Path(path)) = bound else {
        return Ok(Ok(()));
    };

    Ok(match walk(context, signature, path)? {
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
) -> BindingQueryResult<Option<Option<TypeExpressionTemplate>>> {
    Ok(match projected(context, ty)? {
        Shape::Elements(element) => Some(Some(element)),
        Shape::RawPointer(element) => Some(element),
        _ => None,
    })
}

/// Returns the shape of a value that a field, a tuple element, an index or a range selects on. A borrow and a box
/// select on their targets, and a raw pointer doesn't.
fn projected(context: &CompilationBindingContext<'_>, mut ty: TypeExpressionTemplate) -> BindingQueryResult<Shape> {
    loop {
        match shape(context, &ty)? {
            Shape::Borrow(target) | Shape::Box(target) => ty = target,
            shape => return Ok(shape),
        }
    }
}

fn shape(context: &CompilationBindingContext<'_>, ty: &TypeExpressionTemplate) -> BindingQueryResult<Shape> {
    Ok(match ty {
        TypeExpressionTemplate::Borrow { target, .. } => Shape::Borrow((**target).clone()),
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

            named(context, *definition, first)
        }
        TypeExpressionTemplate::Resolved(ty) => {
            let resolved = TypeExpressionTemplate::Resolved;

            match context.semantic_values.type_data(*ty) {
                TypeData::Borrow { target, .. } => Shape::Borrow(resolved(*target)),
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

                    named(context, *definition, first)
                }
                TypeData::ContextualSelf(SelfTypeContext::NamedType(NamedTypeSymbolId::Struct(owner))) => {
                    Shape::Struct(*owner)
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

/// Returns the shape of a value of a named type, where `first` is its first type argument.
fn named(
    context: &CompilationBindingContext<'_>,
    definition: NamedTypeSymbolId,
    first: Option<TypeExpressionTemplate>,
) -> Shape {
    match (definition, compiler_known_representation(context.compilation(), definition)) {
        (_, Some(RepresentationRole::RawPointer)) => Shape::RawPointer(first),
        (_, Some(RepresentationRole::ScalarUsize)) => Shape::Index,
        (NamedTypeSymbolId::Struct(owner), None) => Shape::Struct(owner),
        _ => Shape::Other,
    }
}
