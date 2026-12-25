//! The parts that a value of a type is made of.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bray_bound_tree::StorageProjection;
use bray_checker::flow::ContainedParts;
use bray_compiler_known::RepresentationRole;
use bray_diagnostics::DiagnosticBag;
use bray_symbols::{
    AnySymbolId, DeclaredStorageShape, GenericArgument, GenericSubstitutionId, NamedTypeSymbolId, PredicateDomain,
    SelfTypeContext, SymbolOrdinal, TypeData, TypeId, TypeWalk,
};

use super::Compilation;
use super::basic_types::ContentLocation;
use super::checker::CompilationCheckerContext;
use super::type_cycles::TELLING_VERSIONS;
use crate::fact::{CancellationToken, CompilationFactKey, FactQueryError};

/// One part of a value of a struct or union.
#[derive(Clone, Copy, Debug)]
pub(in crate::compilation) struct TypePart {
    /// The field that holds the part, when the part is a field.
    pub(in crate::compilation) field: Option<AnySymbolId>,
    /// How the storage of the whole value selects the part. A part without a field has a position instead.
    pub(in crate::compilation) selector: StorageProjection,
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
    ) -> Result<Option<Arc<[TypePart]>>, FactQueryError> {
        let cell = self.state.type_fields.cell((definition, substitution));

        cell.get_or_compute(
            &self.state.fact_runtime,
            CompilationFactKey::TypeFields(definition, substitution),
            cancellation,
            || self.compute_type_fields(definition, substitution, cancellation),
        )
        .cloned()
    }

    fn compute_type_fields(
        &self,
        definition: NamedTypeSymbolId,
        substitution: GenericSubstitutionId,
        cancellation: &CancellationToken,
    ) -> Result<Option<Arc<[TypePart]>>, FactQueryError> {
        let representation = self.declared_type_representation_with_cancellation(definition, cancellation)?;

        let declared = representation.value();

        // An invalid declaration was reported where it is written.
        if declared.is_recovered() || declared.is_incomplete() {
            return Ok(Some(Arc::default()));
        }

        if declared.opaque_size().is_some() {
            return Ok(None);
        }

        let members: Vec<_> = match declared.storage() {
            DeclaredStorageShape::Structure(members) => members
                .iter()
                .map(|member| {
                    let field = member.field();

                    (
                        field.map(AnySymbolId::from),
                        field.map(StorageProjection::ProductField),
                        member.ty(),
                    )
                })
                .collect(),
            DeclaredStorageShape::Union(variants) => variants
                .iter()
                .flat_map(|variant| variant.members().iter().map(|member| (variant.variant(), member)))
                .map(|(variant, member)| {
                    let field = member.field();
                    let selector = field.map(|field| StorageProjection::ActiveUnionPayloadField { variant, field });

                    (field.map(AnySymbolId::from), selector, member.ty())
                })
                .collect(),
        };

        members
            .into_iter()
            .zip(0..)
            .map(|((field, selector, template), position)| {
                let ty = self.resolve_codegen_type(template, substitution, cancellation)?;

                Ok(TypePart {
                    field,
                    selector: selector.unwrap_or(StorageProjection::TupleElement(SymbolOrdinal::new(position))),
                    ty,
                })
            })
            .collect::<Result<_, _>>()
            .map(Some)
    }

    /// Returns a type with the type members of traits, such as `T(Source).Input`, replaced by the types that the
    /// implementations give them, and with the values of its constant expressions. One that isn't decided yet stays.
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
                if let Some((_, content)) = self.basic_content_of(*definition, *substitution)? {
                    return Ok(vec![content]);
                }

                match self.available_compiler_known_symbols().type_representation(values, ty) {
                    Some(role) if is_raw_pointer(role) => Vec::new(),
                    Some(RepresentationRole::Future) => self.type_arguments(*substitution)?,
                    _ => match self.type_fields(*definition, *substitution, cancellation)? {
                        Some(fields) => fields.iter().map(|part| part.ty).collect(),
                        // The arguments of a type that doesn't show its parts say what they can be.
                        None => self.type_arguments(*substitution)?,
                    },
                }
            }
        })
    }

    /// Returns the parts that lead from values of `types` to the values in them whose types require something trusted.
    /// What a reference in a value leads to counts too, but not what only trusted statements say is there: what a pointer
    /// addresses, also one that owns or shares its memory, and what storage holds that may be empty.
    pub(in crate::compilation) fn parts_with_trusted_requirements(
        &self,
        types: impl IntoIterator<Item = TypeId>,
        cancellation: &CancellationToken,
    ) -> Result<ContainedParts, FactQueryError> {
        let values = self.semantic_value_store()?;
        let mut walk = TypeWalk::new(values, types.into_iter().map(|ty| values.unborrowed_type(ty)));
        let mut parts = ContainedParts::new();
        let mut holders = BTreeMap::<_, Vec<_>>::new();
        let mut leading = Vec::new();

        while let Some(ty) = walk.next_type() {
            cancellation.check()?;

            if let TypeData::Named { definition, .. } = values.type_data(ty)
                && self
                    .declared_type_requirements(definition.into_any(), cancellation)?
                    .value()
                    .iter()
                    .any(|requirement| requirement.domain() == PredicateDomain::Trusted)
            {
                leading.push(ty);
            }

            if walk.repeats(TELLING_VERSIONS) {
                continue;
            }

            let selected = self.selected_parts(ty, cancellation)?;

            walk.add_parts(selected.iter().map(|(_, part)| values.unborrowed_type(*part)));

            for (selector, part) in selected {
                holders.entry(values.unborrowed_type(part)).or_default().push(ty);
                parts.insert((ty, selector), part);
            }
        }

        let mut kept = BTreeSet::new();

        while let Some(ty) = leading.pop() {
            if kept.insert(ty) {
                leading.extend(holders.get(&ty).into_iter().flatten());
            }
        }

        parts.retain(|_, part| kept.contains(&values.unborrowed_type(*part)));

        Ok(parts)
    }

    /// Returns the parts of a value with how its storage selects each of them, without what a pointer addresses and what
    /// storage holds that may be empty.
    fn selected_parts(
        &self,
        ty: TypeId,
        cancellation: &CancellationToken,
    ) -> Result<Vec<(StorageProjection, TypeId)>, FactQueryError> {
        let values = self.semantic_value_store()?;

        if let TypeData::Named { definition, substitution } = values.type_data(ty) {
            let role = self.available_compiler_known_symbols().type_representation(values, ty);

            if role.is_some_and(is_raw_pointer) {
                return Ok(Vec::new());
            }

            return Ok(match self.basic_content_of(*definition, *substitution)? {
                Some((basic, _)) if basic.may_be_empty || basic.location == ContentLocation::Addressed => Vec::new(),
                Some((_, content)) => vec![(StorageProjection::OwnedTarget, content)],
                None => self
                    .type_fields(*definition, *substitution, cancellation)?
                    .unwrap_or_default()
                    .iter()
                    .map(|part| (part.selector, part.ty))
                    .collect(),
            });
        }

        let selector = match values.type_data(ty) {
            TypeData::Tuple(elements) => {
                return Ok((0..)
                    .map(|position| StorageProjection::TupleElement(SymbolOrdinal::new(position)))
                    .zip(elements.iter().copied())
                    .collect());
            }
            TypeData::OwnedIndirection { target, .. } => return Ok(vec![(StorageProjection::OwnedTarget, *target)]),
            TypeData::Nullable(_) => StorageProjection::NullableValue,
            _ => StorageProjection::AnyElement,
        };

        Ok(self
            .part_types(ty, cancellation)?
            .into_iter()
            .map(|part| (selector, part))
            .collect())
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

/// Whether a value of a type with this representation only addresses what its type names, without holding it.
const fn is_raw_pointer(role: RepresentationRole) -> bool {
    matches!(
        role,
        RepresentationRole::RawPointer | RepresentationRole::DevicePointer | RepresentationRole::FunctionPointer
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bray_symbols::{TypeData, TypeId};

    use super::TypePart;
    use crate::Compilation;
    use crate::test_support::{compilation, source_function_parameter_type, source_input};

    const SOURCE: &str = r"module app;

        struct Pair<T>
        {
            first: T;
            second: i32;
        }

        func take(pos pair: Pair<i64>) -> i64 { return pair.first; }
        func short(pos value: i32) -> i32 { return value; }
        func long(pos value: i64) -> i64 { return value; }";

    #[test]
    fn fields_have_the_types_that_the_generic_arguments_give_them() {
        let compilation = compilation(SOURCE);
        let short = source_function_parameter_type(&compilation, "short");
        let long = source_function_parameter_type(&compilation, "long");

        assert_eq!(field_types(&compilation), [long, short]);
        assert!(Arc::ptr_eq(&fields(&compilation), &fields(&compilation)));
    }

    #[test]
    fn an_edited_field_gets_its_new_type() {
        let previous = compilation(SOURCE);

        assert_eq!(field_types(&previous).len(), 2);

        let edited = previous.updated_sources(vec![source_input(
            &SOURCE.replace("second: i32", "second: i64"),
            1,
        )]);

        let long = source_function_parameter_type(&edited, "long");

        assert_eq!(field_types(&edited), [long, long]);
    }

    fn field_types(compilation: &Compilation) -> Vec<TypeId> {
        fields(compilation).iter().map(|field| field.ty).collect()
    }

    /// Returns the fields of the type of the parameter of `take`.
    fn fields(compilation: &Compilation) -> Arc<[TypePart]> {
        let values = compilation.semantic_value_store().expect("fixture has semantic values");

        let TypeData::Named { definition, substitution } =
            *values.type_data(source_function_parameter_type(compilation, "take"))
        else {
            panic!("fixture parameter has a struct type");
        };

        compilation
            .type_fields(definition, substitution, &compilation.state.cancellation)
            .expect("fixture fields resolve")
            .expect("a struct shows its fields")
    }
}
