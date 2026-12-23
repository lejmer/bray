use bray_binder::SymbolQueryProvider;
use bray_checker::flow::WriteSet;
use bray_compiler_known::RepresentationRole;
use bray_symbols::{
    AccessPath, AccessPathStep, BorrowKind, GenericArgument, ReceiverMode, SemanticValueStore, StructFieldTypeQuery,
    SymbolQueryRequest, TypeData, TypeId,
};

use super::super::borrows::TypeContents;
use super::callable::input_position;
use crate::compilation::Compilation;
use crate::compilation::binder::{ClauseInputs, binding_query_error};
use crate::compilation::foreign::compiler_known_representation;
use crate::fact::{CancellationToken, FactQueryError};

impl Compilation {
    /// Returns the owned raw pointer inputs that the entries name only through the pointer's target, such as `pointer.*`.
    /// The result can depend on the value stored where such a pointer points, but not on what the pointer itself depends
    /// on.
    pub(super) fn behind_pointers(
        &self,
        declaration: &ClauseInputs,
        paths: &[AccessPath],
        cancellation: &CancellationToken,
    ) -> Result<Vec<u32>, FactQueryError> {
        let values = self.semantic_value_store()?;

        let first = declaration.first_parameter();
        let mut behind = Vec::new();

        for (parameter, position) in declaration.parameters().iter().zip(first..) {
            let mut naming = paths
                .iter()
                .filter(|path| input_position(*path.root(), first) == Some(position))
                .peekable();

            if naming.peek().is_none()
                || !naming.all(|path| path.borrow().is_none() && path.steps().first() == Some(&AccessPathStep::Target))
            {
                continue;
            }

            let is_pointer = self
                .resolve_declared_type(parameter, cancellation)?
                .is_some_and(|ty| raw_pointer_target(self, values, ty).is_some());

            if is_pointer {
                behind.push(position);
            }
        }

        Ok(behind)
    }

    /// Returns for each input of a declaration whether the result can depend on the borrows stored directly in it. It can
    /// when the result type `has_place` for a borrow, and when the inputs reach a callable value whose result can contain
    /// a borrow. Otherwise it can depend only on the borrows within values of types that the declaration doesn't know, so
    /// it keeps those stored directly in an input that holds such an `unknown` value outside its borrows.
    pub(super) fn keeps_stored(
        &self,
        declaration: &ClauseInputs,
        has_place: bool,
        unknown: &mut TypeContents,
        cancellation: &CancellationToken,
    ) -> Result<Vec<bool>, FactQueryError> {
        let reach = self.input_reach(declaration, cancellation)?;

        let types = reach.iter().map(InputReach::brought_type).collect::<Vec<_>>();

        let mut callables = TypeContents::borrowing_callables();
        let mut reaches_callable = has_place;

        for ty in types.iter().flatten() {
            reaches_callable = reaches_callable || self.may_contain(*ty, &mut callables)?;
        }

        if reaches_callable {
            return Ok(vec![true; types.len()]);
        }

        types
            .iter()
            .map(|ty| match ty {
                Some(ty) => self.may_contain(*ty, unknown),
                None => Ok(true),
            })
            .collect()
    }

    /// Returns whether the steps of a clause entry go through a shared borrow stored in an input, where `ty` is the type
    /// behind the borrow that the call lends. A step into a part goes through the borrows on the way to it.
    pub(super) fn goes_through_stored_borrow(
        &self,
        mut ty: TypeId,
        steps: &[AccessPathStep],
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let context = self.binding_context(cancellation)?;

        for step in steps.strip_prefix(&[AccessPathStep::Target]).unwrap_or(steps) {
            if !matches!(step, AccessPathStep::Target) {
                while let TypeData::Borrow { kind, target } = *values.type_data(ty) {
                    if kind == BorrowKind::Shared {
                        return Ok(true);
                    }

                    ty = target;
                }
            }

            ty = match (step, values.type_data(ty)) {
                (AccessPathStep::Target, TypeData::Borrow { kind: BorrowKind::Shared, .. }) => return Ok(true),
                (
                    AccessPathStep::Target,
                    TypeData::Borrow { target, .. } | TypeData::OwnedIndirection { target, .. },
                ) => *target,
                (AccessPathStep::Field(field), TypeData::Named { substitution, .. }) => {
                    let template = context
                        .resolve_symbol_query(SymbolQueryRequest::<StructFieldTypeQuery>::new(*field))
                        .map_err(binding_query_error)?;

                    self.resolve_codegen_type(template.value(), *substitution, cancellation)?
                }
                (AccessPathStep::TupleElement(index), TypeData::Tuple(elements)) => {
                    elements[index.to_index().expect("a tuple element position fits")]
                }
                // Elements, ranges and raw memory end what the steps can follow.
                _ => return Ok(false),
            };
        }

        Ok(false)
    }

    /// Returns what a callable can do with each of its inputs, where the declaration that its callers rely on states the
    /// inputs `stated`.
    ///
    /// An input is lent only when that declaration says so. An implementation can write `&mut Node` where the trait
    /// writes `T`, and generic code hands over the borrow like any other value of `T`.
    pub(in crate::compilation::lowering) fn own_reach(
        &self,
        own: &ClauseInputs,
        stated: &ClauseInputs,
        cancellation: &CancellationToken,
    ) -> Result<Vec<InputReach>, FactQueryError> {
        let mut reach = self.input_reach(own, cancellation)?;

        for (own, stated) in reach.iter_mut().zip(self.input_reach(stated, cancellation)?) {
            if stated.lent.is_none() {
                own.lent = None;
            }
        }

        Ok(reach)
    }

    /// Returns what a callable can do with each of its inputs, in the order of the declaration.
    pub(in crate::compilation::lowering) fn input_reach(
        &self,
        inputs: &ClauseInputs,
        cancellation: &CancellationToken,
    ) -> Result<Vec<InputReach>, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut reach = Vec::new();

        if let Some(receiver) = inputs.receiver() {
            let subject = self.self_subject(receiver.ty(), cancellation)?;

            reach.push(match receiver.mode() {
                ReceiverMode::Shared => InputReach {
                    lent: Some((BorrowKind::Shared, subject)),
                    changes: Changes::Nothing,
                },
                ReceiverMode::Mutable => InputReach {
                    lent: Some((BorrowKind::Mutable, subject)),
                    changes: Changes::Whole(subject),
                },
                ReceiverMode::Consuming | ReceiverMode::ConsumingMutable => {
                    InputReach { lent: None, changes: Changes::Behind(subject) }
                }
            });
        }

        for parameter in inputs.parameters() {
            reach.push(match self.resolve_declared_type(parameter, cancellation)? {
                Some(ty) => InputReach {
                    lent: match values.type_data(ty) {
                        TypeData::Borrow { kind, target } => Some((*kind, *target)),
                        _ => None,
                    },
                    changes: Changes::Behind(ty),
                },
                None => InputReach { lent: None, changes: Changes::Nothing },
            });
        }

        Ok(reach)
    }

    /// Whether a callable can store the borrow that it is lent at a position in what another input lets it change,
    /// because the type there has a place for it. What an opaque callable changes has such a place also in a type that
    /// the caller doesn't know.
    pub(super) fn stores_lent(
        &self,
        reach: &[InputReach],
        position: u32,
        writes: Option<&WriteSet>,
        is_opaque: bool,
    ) -> Result<bool, FactQueryError> {
        let position_index = usize::try_from(position).expect("a position fits");

        // An implementation that takes more inputs than the member of its trait is an error already.
        let Some((kind, target)) = reach.get(position_index).and_then(|input| input.lent) else {
            return Ok(false);
        };

        for (other, input) in (0..).zip(reach) {
            if other == position || writes.is_some_and(|writes| !writes.includes(other)) {
                continue;
            }

            let takes_unknown = match input.changes {
                Changes::Whole(ty) | Changes::Behind(ty) => {
                    is_opaque
                        && !self.semantic_value_store()?.type_is_concrete(ty)
                        && self.may_contain(ty, &mut TypeContents::stored_borrows())?
                }
                Changes::Nothing => false,
            };

            let has_place = match input.changes {
                Changes::Nothing => false,
                Changes::Whole(ty) => self.may_contain(ty, &mut TypeContents::place(kind, target))?,
                Changes::Behind(ty) => self.may_contain(ty, &mut TypeContents::changeable_place(kind, target))?,
            };

            if takes_unknown || has_place {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

/// What a callable can do with one of its inputs.
pub(in crate::compilation::lowering) struct InputReach {
    /// The kind and target of the borrow that a call lends through the input.
    pub(super) lent: Option<(BorrowKind, TypeId)>,
    /// What the callable can change through the input.
    pub(super) changes: Changes,
}

impl InputReach {
    /// Returns the type of the value that brings the borrows which are already inside the input, behind the borrow that
    /// the call lends when there is one. It is unknown when the type of the input has an error.
    pub(in crate::compilation::lowering) fn brought_type(&self) -> Option<TypeId> {
        match (self.lent, self.changes) {
            (Some((_, target)), _) => Some(target),
            (None, Changes::Behind(ty) | Changes::Whole(ty)) => Some(ty),
            (None, Changes::Nothing) => None,
        }
    }
}

/// What a callable can change through an input.
#[derive(Clone, Copy)]
pub(super) enum Changes {
    /// Nothing.
    Nothing,
    /// The value of this type itself, which the call borrows mutably.
    Whole(TypeId),
    /// What the mutable borrows in a value of this type lead to.
    Behind(TypeId),
}

/// Returns the type of the target of a raw pointer type, or nothing for any other type.
pub(in crate::compilation::lowering) fn raw_pointer_target(
    compilation: &Compilation,
    values: &SemanticValueStore,
    ty: TypeId,
) -> Option<TypeId> {
    let TypeData::Named { definition, substitution } = *values.type_data(ty) else {
        return None;
    };

    if compiler_known_representation(compilation, definition) != Some(RepresentationRole::RawPointer) {
        return None;
    }

    match values.generic_substitution_data(substitution).bindings().first()?.argument() {
        GenericArgument::Type(target) => Some(target),
        GenericArgument::Constant(_) => None,
    }
}
