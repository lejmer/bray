use std::collections::{BTreeSet, HashSet};

use bray_bound_tree::BoundUnitKey;
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirProjection, MirStorageKind, MirUnit};
use bray_symbols::{NamedTypeSymbolId, SelfTypeContext, TypeData, TypeId};

use super::super::Compilation;
use super::super::substitution::open_named_type;
use super::borrows::TypeContents;
use super::callees::declared_calls;
use super::declared_inputs::raw_pointer_target;
use super::limited::BodyScope;
use crate::fact::{CancellationToken, FactQueryError};

/// What the flow checker needs to know about the types in a body.
pub(super) struct BodyBorrowTypes {
    /// Which types can contain a borrow.
    pub(super) any: TypeContents,
    /// Which types can contain a borrow that isn't a raw pointer.
    pub(super) references: TypeContents,
    /// Which types can contain a borrow that the body itself can name.
    pub(super) named: TypeContents,
    /// Which types of inputs let code store a borrow in what they lead to.
    pub(super) stored: TypeContents,
    /// Which types let code that gets a value store a borrow that the body can name in what the value leads to.
    pub(super) stored_named: TypeContents,
    /// Which types let code that gets a value store a borrow in what the value leads to, whatever the types are that the
    /// body doesn't know.
    pub(super) stored_known: TypeContents,
    /// Which types can contain more than one borrow, without what lies behind their borrows.
    pub(super) several: HashSet<TypeId>,
    /// Which types have a borrow that leads to further borrows that the body can store a borrow behind.
    pub(super) deeper: TypeContents,
    /// Which types have guarded storage that can take in a borrow, in them or behind a borrow in them.
    pub(super) guarded: TypeContents,
    /// Which types code can change behind a shared borrow.
    pub(super) shared: TypeContents,
    /// Which types have a place for a borrow or a raw pointer through which code can change what it leads to. Only for the
    /// types in a body that uses a static.
    pub(super) changing: TypeContents,
    /// The same without raw pointers. Only for the types in a body where a declaration says that a result can lead outside
    /// the program.
    pub(super) changing_references: TypeContents,
    /// Whether a value of a type that the body doesn't know can take in a borrow that the body makes.
    pub(super) unknown_takes_borrows: bool,
}

impl Compilation {
    /// Finds out which types in a body, and in the parts of inputs that results keep, can contain which borrows.
    pub(super) fn body_borrow_types(
        &self,
        mir: &MirUnit,
        parts: impl Iterator<Item = TypeId>,
        names_external: bool,
        key: &BoundUnitKey,
        scope: BodyScope<'_>,
        cancellation: &CancellationToken,
    ) -> Result<BodyBorrowTypes, FactQueryError> {
        let values = self.semantic_value_store()?;
        let premises = self.stated_type_conditions(key, scope.guards(), cancellation)?.into();
        let mut any = TypeContents::borrows().with_premises(&premises);
        let mut references = TypeContents::references().with_premises(&premises);
        let mut named = TypeContents::places();
        let mut stored = TypeContents::stored_borrows().with_premises(&premises);
        let mut stored_named = TypeContents::stored_places();
        let mut several = HashSet::new();
        let mut deeper = TypeContents::deeper_stores().with_premises(&premises);
        let mut guarded = TypeContents::guarded_borrows().with_premises(&premises);
        let mut shared = TypeContents::shared_changes();
        let mut changing = TypeContents::changing_borrows();
        let mut changing_references = TypeContents::changing_references();

        let uses_static = mir
            .storages()
            .iter()
            .any(|storage| matches!(storage.kind(), MirStorageKind::Static(_)));

        // Most values of a body share a few types.
        let mut asked = HashSet::new();

        for ty in mir
            .storages()
            .iter()
            .map(|storage| storage.ty())
            .chain(mir.values().iter().map(|value| value.ty()))
            .chain(accessed_types(mir))
            .chain(parts)
            .filter(|ty| asked.insert(*ty))
        {
            self.may_contain(ty, &mut any)?;
            self.may_contain(ty, &mut references)?;
            self.may_contain(ty, &mut named)?;
            self.may_contain(ty, &mut stored)?;
            self.may_contain(ty, &mut stored_named)?;
            self.may_contain(ty, &mut deeper)?;
            self.may_contain(ty, &mut guarded)?;
            self.may_contain(ty, &mut shared)?;

            if uses_static {
                self.may_contain(ty, &mut changing)?;
            }

            if names_external {
                self.may_contain(ty, &mut changing_references)?;
            }

            if self.holds_several_borrows(ty, &mut BTreeSet::new(), &mut any)? {
                several.insert(ty);
            }

            if let TypeData::Borrow { target, .. } = values.type_data(ty) {
                self.may_contain(*target, &mut any)?;
                self.may_contain(*target, &mut references)?;
                self.may_contain(*target, &mut named)?;
                self.may_contain(*target, &mut stored)?;
                self.may_contain(*target, &mut stored_named)?;
                self.may_contain(*target, &mut deeper)?;
                self.may_contain(*target, &mut guarded)?;

                if self.holds_several_borrows(*target, &mut BTreeSet::new(), &mut any)? {
                    several.insert(*target);
                }

                self.may_contain(*target, &mut shared)?;

                if uses_static {
                    self.may_contain(*target, &mut changing)?;
                }

                if names_external {
                    self.may_contain(*target, &mut changing_references)?;
                }
            }

            if let Some(target) = raw_pointer_target(self, values, ty) {
                self.may_contain(target, &mut any)?;
            }
        }

        let stored_known = stored_named.clone();

        // The two differ only for values of a type that the body doesn't know.
        let unknown_takes_borrows =
            !named.agrees_with(&any) && self.unknown_types_take_borrows(key, mir, cancellation)?;

        if unknown_takes_borrows {
            named = any.clone();
            stored_named = stored.clone();
        }

        Ok(BodyBorrowTypes {
            any,
            references,
            named,
            stored,
            stored_named,
            stored_known,
            several,
            deeper,
            guarded,
            shared,
            changing,
            changing_references,
            unknown_takes_borrows,
        })
    }

    /// Returns whether a value of a type can contain more than one borrow, without what lies behind its borrows. Code that
    /// doesn't know a type can't take its values apart, so such a value counts as one. `borrows` knows which types can
    /// contain a borrow, and `visiting` has the types around this one.
    pub(super) fn holds_several_borrows(
        &self,
        ty: TypeId,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        borrows: &mut TypeContents,
    ) -> Result<bool, FactQueryError> {
        let values = self.semantic_value_store()?;
        let available = self.available_compiler_known_symbols();
        let cancellation = &self.state.cancellation;

        if !self.may_contain(ty, borrows)? {
            return Ok(false);
        }

        let parts = match values.type_data(ty) {
            TypeData::Borrow { .. }
            | TypeData::ExactInteger { .. }
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => return Ok(false),
            // A sequence has room for several values.
            TypeData::Array { .. } | TypeData::FlexibleArray(_) | TypeData::Slice(_) => return Ok(true),
            TypeData::Nullable(target) | TypeData::OwnedIndirection { target, .. } => vec![*target],
            TypeData::Tuple(elements) => elements.to_vec(),
            TypeData::ContextualSelf(SelfTypeContext::NamedType(definition)) => {
                vec![open_named_type(
                    &self.binding_context(cancellation)?,
                    *definition,
                )?]
            }
            TypeData::Named { definition, substitution } => {
                // So has the memory that a pointer owns.
                if self
                    .basic_content_of(*definition, *substitution)?
                    .is_some_and(|(basic, _)| basic.owns_address())
                    || self.raw_buffer_element(*definition, *substitution, cancellation)?.is_some()
                {
                    return Ok(true);
                }

                match available.type_representation(values, ty) {
                    Some(RepresentationRole::RawPointer) => return Ok(false),
                    Some(role @ (RepresentationRole::Atomic | RepresentationRole::Uninit)) => vec![
                        available
                            .unary_representation_argument(values, role, ty)
                            .expect("protected storage keeps its payload type"),
                    ],
                    Some(RepresentationRole::Future | RepresentationRole::Task) => return Ok(true),
                    _ => {
                        // A type inside itself can hold what the type around it holds.
                        if !visiting.insert(*definition) {
                            return Ok(true);
                        }

                        let Some(fields) = self.known_fields(*definition, *substitution, cancellation)? else {
                            visiting.remove(definition);

                            return Ok(true);
                        };

                        let several =
                            self.hold_several_borrows(fields.iter().map(|field| field.ty), visiting, borrows)?;

                        visiting.remove(definition);

                        return Ok(several);
                    }
                }
            }
            TypeData::Error
            | TypeData::Callable(_)
            | TypeData::ContextualSelf(SelfTypeContext::Implementation(_))
            | TypeData::Generator(_)
            | TypeData::TraitView(_) => return Ok(true),
        };

        self.hold_several_borrows(parts, visiting, borrows)
    }

    /// Returns whether the parts of a value can contain more than one borrow together.
    fn hold_several_borrows(
        &self,
        parts: impl IntoIterator<Item = TypeId>,
        visiting: &mut BTreeSet<NamedTypeSymbolId>,
        borrows: &mut TypeContents,
    ) -> Result<bool, FactQueryError> {
        let mut found = false;

        for part in parts {
            if self.may_contain(part, borrows)? {
                if found || self.holds_several_borrows(part, visiting, borrows)? {
                    return Ok(true);
                }

                found = true;
            }
        }

        Ok(false)
    }

    /// Returns whether a call of the body returns a value of a type that the body doesn't know, which may hold a borrow
    /// that the call is lent.
    ///
    /// Only a `borrows(...)` clause can say that. The callee can put the borrow into a part whose type it doesn't know
    /// either, when it gets that part from code that knows the type.
    pub(super) fn calls_lend_to_unknown_types(
        &self,
        mir: &MirUnit,
        cancellation: &CancellationToken,
    ) -> Result<bool, FactQueryError> {
        let mut unknown = TypeContents::unknown_parts();

        for (call, callable) in declared_calls(mir) {
            if !self.may_contain(call.result().ty(), &mut unknown)? {
                continue;
            }

            let (signature, contract) = self.signature_and_contract(callable, cancellation)?;

            // Only an entry that borrows keeps the borrow that the call is lent.
            let keeps_lent = contract.value().clauses().borrows().is_some_and(|kept| {
                kept.iter().filter(|entry| entry.borrow().is_some()).any(|entry| {
                    signature
                        .value()
                        .clauses()
                        .borrows()
                        .is_none_or(|borrows| borrows.iter().any(|own| entry.covers(own)))
                })
            });

            if !keeps_lent {
                continue;
            }

            let has_unknown = match self.resolve_declared_type(signature.value().result(), cancellation)? {
                Some(result) => self.may_contain(result, &mut unknown)?,
                None => true,
            };

            if has_unknown {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

/// Returns the types of the parts that a body reaches inside its storage, and of the constants in its operations.
fn accessed_types(mir: &MirUnit) -> BTreeSet<TypeId> {
    let mut types = BTreeSet::new();

    for operation in mir.operations() {
        operation
            .kind()
            .for_each_operand(|operand| types.extend(operand.explicit_type()));
    }

    let mut visit = |_, projections: &[MirProjection], _| {
        types.extend(projections.iter().map(MirProjection::result_type));
    };

    for operation in mir.operations() {
        operation.kind().for_each_place_effect(&mut visit);
    }

    for block in mir.blocks() {
        block.terminator().kind().for_each_place_effect(&mut visit);

        block
            .terminator()
            .kind()
            .for_each_successor_edge(|successor| successor.for_each_place_effect(&mut visit));
    }

    types
}
