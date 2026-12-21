//! The parts that a value of a type is made of.

use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnySymbolId, DeclaredStorageShape, GenericArgument, GenericSubstitutionId, NamedTypeSymbolId, SelfTypeContext,
    TypeData, TypeId,
};

use super::Compilation;
use super::checker::CompilationCheckerContext;
use crate::fact::{CancellationToken, FactQueryError};

/// One part of a value of a struct or union.
#[derive(Clone, Copy, Debug)]
pub(in crate::compilation) struct TypePart {
    /// The field that holds the part, when the part is a field.
    pub(in crate::compilation) field: Option<AnySymbolId>,
    /// The type of the part.
    pub(in crate::compilation) ty: TypeId,
}

impl Compilation {
    /// Returns the fields of a struct or union with their types in this application, or nothing when the type doesn't
    /// show its parts.
    pub(in crate::compilation) fn type_fields(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<Vec<TypePart>>, FactQueryError> {
        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        let declared = representation.value();

        // An invalid declaration was reported where it is written.
        if declared.is_recovered() || declared.is_incomplete() {
            return Ok(Some(Vec::new()));
        }

        if declared.opaque_size().is_some() {
            return Ok(None);
        }

        let members: Vec<_> = match declared.storage() {
            DeclaredStorageShape::Structure(members) => members
                .iter()
                .map(|member| (member.field().map(AnySymbolId::from), member.ty()))
                .collect(),
            DeclaredStorageShape::Union(variants) => variants
                .iter()
                .flat_map(|variant| variant.members().iter())
                .map(|member| (member.field().map(AnySymbolId::from), member.ty()))
                .collect(),
        };

        members
            .into_iter()
            .map(|(field, template)| {
                let ty = self.resolve_codegen_type(template, substitution, cancellation)?;
                let ty = self.with_selected_type_members(ty, cancellation)?;

                Ok(TypePart { field, ty })
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    /// Returns a type with the type members of traits, such as `T(Source).Input`, replaced by the types that the
    /// implementations give them. One that no implementation decides yet stays.
    pub(in crate::compilation) fn with_selected_type_members(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<TypeId, FactQueryError> {
        let context = CompilationCheckerContext::new(self.binding_context(cancellation)?);

        // A member without a type was reported where it is written.
        Ok(bray_checker::normalize_type_valued_members(
            &context,
            ty,
            &mut DiagnosticBag::new(),
        )?)
    }

    /// Returns the types of the parts of a value, with the values in the memory that it owns or shares. What it only
    /// borrows or reaches through a raw pointer isn't a part, and neither is what a function value or a trait view hides.
    pub(in crate::compilation) fn part_types(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        let values = self.semantic_value_store()?;

        Ok(match values.type_data(ty) {
            TypeData::Error
            | TypeData::ExactInteger { .. }
            | TypeData::Borrow { .. }
            | TypeData::Callable(_)
            | TypeData::TraitView(_)
            | TypeData::TypeParameter(_)
            | TypeData::ContextualSelf(SelfTypeContext::Trait(_))
            | TypeData::TypeValuedMemberProjection { .. } => Vec::new(),
            TypeData::ContextualSelf(SelfTypeContext::NamedType(_) | SelfTypeContext::Implementation(_)) => {
                vec![self.self_subject(ty, cancellation)?]
            }
            TypeData::Tuple(elements) => elements.to_vec(),
            TypeData::Array { element, .. }
            | TypeData::FlexibleArray(element)
            | TypeData::Slice(element)
            | TypeData::Generator(element)
            | TypeData::Nullable(element) => vec![*element],
            TypeData::OwnedIndirection { storage, target } => vec![*storage, *target],
            TypeData::Named { definition, substitution } => {
                if let Some((_, content)) = self.memory_field(*definition, *substitution)? {
                    return Ok(vec![content]);
                }

                match self.available_compiler_known_symbols().type_representation(values, ty) {
                    Some(
                        RepresentationRole::RawPointer
                        | RepresentationRole::DevicePointer
                        | RepresentationRole::FunctionPointer,
                    ) => Vec::new(),
                    Some(
                        RepresentationRole::Atomic
                        | RepresentationRole::Uninit
                        | RepresentationRole::Future
                        | RepresentationRole::Task,
                    ) => self.type_arguments(*substitution)?,
                    _ => match self.type_fields(*definition, *substitution, cancellation)? {
                        Some(fields) => fields.into_iter().map(|part| part.ty).collect(),
                        // The arguments of a type that doesn't show its parts say what they can be.
                        None => self.type_arguments(*substitution)?,
                    },
                }
            }
        })
    }

    pub(in crate::compilation) fn type_arguments(
        &self,
        substitution: GenericSubstitutionId,
    ) -> Result<Vec<TypeId>, FactQueryError> {
        Ok(self
            .semantic_value_store()?
            .generic_substitution_data(substitution)
            .bindings()
            .iter()
            .filter_map(|binding| match binding.argument() {
                GenericArgument::Type(ty) => Some(ty),
                GenericArgument::Constant(_) => None,
            })
            .collect())
    }
}
