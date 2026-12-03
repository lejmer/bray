use bray_package_interface::{
    DependencyInterfaceId, InterfaceConstantTermId, InterfaceConstantValueId,
    InterfaceStorageMember, InterfaceStorageShape, InterfaceSymbolReference,
    InterfaceTypeRepresentation, InterfaceUnionStorageVariant, InterfaceUnionTag,
};
use bray_symbols::{
    AnySymbolId, ConstantTermId, ConstantValueId, ConstantValueKind, DeclaredStorageShape,
    SymbolKeyData,
};

use super::super::PackageInterfaceExportError;

use super::context::{SemanticExporter, export_acyclic_semantic_value};
use super::implementation::incomplete_type;
use super::templates::{incomplete, index};

impl<'a> SemanticExporter<'a> {
    pub(in crate::compilation::export) fn constant_term_id(
        &mut self,
        id: ConstantTermId,
    ) -> Result<InterfaceConstantTermId, PackageInterfaceExportError> {
        if let Some(id) = self.constant_term_ids.get(&id) {
            return Ok(*id);
        }

        export_acyclic_semantic_value!(
            self,
            active_constant_terms,
            id,
            bray_package_interface::InterfaceSemanticTableKind::ConstantTerm,
            {
                let term = self.value(self.values.constant_term_data(id))?;

                let exported = InterfaceConstantTermId::new(index(self.constant_terms.len())?);

                self.constant_terms.push(term);
                self.constant_term_ids.insert(id, exported);

                Ok(exported)
            }
        )
    }

    pub(in crate::compilation::export) fn constant_value_id(
        &mut self,
        id: ConstantValueId,
    ) -> Result<InterfaceConstantValueId, PackageInterfaceExportError> {
        if let Some(id) = self.constant_value_ids.get(&id) {
            return Ok(*id);
        }

        export_acyclic_semantic_value!(
            self,
            active_constant_values,
            id,
            bray_package_interface::InterfaceSemanticTableKind::ConstantValue,
            {
                let data = self.values.constant_value_data(id);

                assert!(
                    !matches!(data.kind(), ConstantValueKind::Borrowed(_)),
                    "constant observation reached materialized output"
                );

                if !data.kind().is_portable() {
                    return Err(incomplete_type());
                }

                let value = self.value(data)?;
                let exported = InterfaceConstantValueId::new(index(self.constant_values.len())?);

                self.constant_values.push(value);
                self.constant_value_ids.insert(id, exported);

                Ok(exported)
            }
        )
    }

    pub(super) fn type_representation(
        &mut self,
        owner: AnySymbolId,
        representation: &bray_symbols::DeclaredTypeRepresentation,
    ) -> Result<InterfaceTypeRepresentation, PackageInterfaceExportError> {
        let union_tag_type = representation
            .union_tag_type()
            .map(|ty| self.type_id(ty))
            .transpose()?;

        let union_tags = representation
            .union_tags()
            .iter()
            .map(|tag| {
                Ok(InterfaceUnionTag::new(
                    self.symbol_reference(tag.variant().into())?,
                    tag.value().clone(),
                ))
            })
            .collect::<Result<Vec<_>, _>>()?;

        let copy_dependencies = representation
            .copy_dependencies()
            .iter()
            .copied()
            .map(|parameter| self.symbol_reference(parameter.into()))
            .collect::<Result<Vec<_>, _>>()?;

        let storage = match representation.storage() {
            DeclaredStorageShape::Structure(members) => InterfaceStorageShape::Structure(
                self.storage_members(
                    owner,
                    members
                        .iter()
                        .map(|member| (member.field().map(AnySymbolId::from), member.ty())),
                )?
                .into(),
            ),
            DeclaredStorageShape::Union(variants) => InterfaceStorageShape::Union(
                variants
                    .iter()
                    .map(|variant| {
                        let members = self.storage_members(
                            owner,
                            variant
                                .members()
                                .iter()
                                .map(|member| (member.field().map(AnySymbolId::from), member.ty())),
                        )?;

                        Ok(InterfaceUnionStorageVariant::new(
                            self.symbol_reference(variant.variant().into())?,
                            members,
                        ))
                    })
                    .collect::<Result<Vec<_>, PackageInterfaceExportError>>()?
                    .into(),
            ),
        };

        Ok(
            InterfaceTypeRepresentation::new(self.symbol_reference(owner)?)
                .with_layout(
                    representation.layout(),
                    representation.alignment(),
                    representation.packing(),
                    union_tag_type,
                )
                .with_union_tags(union_tags)
                .with_opaque_storage(representation.opaque_size(), representation.is_incomplete())
                .with_tagless_union(representation.is_tagless_union())
                .with_storage(storage)
                .with_copy(representation.copy_contract(), copy_dependencies)
                .with_properties(
                    representation.is_plain_storage(),
                    representation.has_finite_size(),
                ),
        )
    }

    fn storage_members<'b>(
        &mut self,
        owner: AnySymbolId,
        members: impl IntoIterator<
            Item = (
                Option<AnySymbolId>,
                &'b bray_symbols::TypeExpressionTemplate,
            ),
        >,
    ) -> Result<Vec<InterfaceStorageMember>, PackageInterfaceExportError> {
        members
            .into_iter()
            .map(|(field, ty)| {
                let field = field
                    .filter(|field| self.keys.contains_key(field))
                    .map(|field| self.symbol_reference(field))
                    .transpose()?;

                let ty = self.resolve_type_template(owner, ty)?;

                Ok(InterfaceStorageMember::new(field, self.type_id(ty)?))
            })
            .collect()
    }

    pub(in crate::compilation::export) fn symbol_reference(
        &self,
        symbol: AnySymbolId,
    ) -> Result<InterfaceSymbolReference, PackageInterfaceExportError> {
        if let Some(key) = self.keys.get(&symbol) {
            let id = self
                .surface
                .symbol_by_external_key(key)
                .ok_or_else(|| incomplete(symbol))?;

            return Ok(InterfaceSymbolReference::Local(id));
        }

        let imported = if self.graph.symbol_key(symbol).is_none() {
            Some(
                self.compilation
                    .imported_symbol_skeleton_result()
                    .map_err(super::super::fact_query_export_error)?,
            )
        } else {
            None
        };

        let key = self.graph.symbol_key(symbol).or_else(|| {
            imported
                .and_then(|result| result.value().as_deref())
                .and_then(|symbols| symbols.symbol_key(symbol))
        });

        match key.map(|key| key.data()) {
            Some(SymbolKeyData::CompilerKnownDeclaration { .. })
            | Some(SymbolKeyData::Synthesized(_)) => {
                let key = key.cloned().ok_or_else(|| incomplete(symbol))?;

                let reference = bray_package_interface::CompilerKnownSymbolReference::try_new(key)
                    .ok_or_else(|| incomplete(symbol))?;

                Ok(InterfaceSymbolReference::CompilerKnown(reference))
            }
            Some(SymbolKeyData::External(key)) => {
                let dependency = self
                    .surface
                    .dependencies()
                    .iter()
                    .position(|dependency| dependency.package() == key.package_identity())
                    .and_then(|index| u32::try_from(index).ok())
                    .map(DependencyInterfaceId::new)
                    .ok_or_else(|| incomplete(symbol))?;

                Ok(InterfaceSymbolReference::Dependency {
                    dependency,
                    key: key.clone(),
                })
            }
            _ => Err(incomplete(symbol)),
        }
    }
}
