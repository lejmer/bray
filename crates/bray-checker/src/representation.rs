use std::collections::BTreeSet;

use bray_compiler_known::RepresentationRole;
use bray_symbols::{
    AvailableCompilerKnownSymbols, GenericArgument, GenericOwnerId, GenericParameterSymbolId, GenericSubstitutionData,
    NamedTypeSymbolId, SemanticValueStore, StructSymbolId, SymbolProvider, TypeData, TypeId, UnionSymbolId,
};
use num_bigint::BigInt;

use crate::execution_guarantees::Range;
use crate::{CheckerQueryError, CheckerRequestContext, CheckerUnitView};

pub(crate) fn borrow_target_type(values: &SemanticValueStore, ty: TypeId) -> Option<TypeId> {
    match values.type_data(ty) {
        TypeData::Borrow { target, .. } => Some(*target),
        _ => None,
    }
}

pub(crate) fn reference_target_type<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
) -> Option<TypeId> {
    borrow_target_type(request.semantic_values(), ty).or_else(|| {
        [
            RepresentationRole::RawPointer,
            RepresentationRole::FunctionPointer,
            RepresentationRole::DevicePointer,
        ]
        .into_iter()
        .find_map(|role| {
            request.available_compiler_known_symbols().unary_representation_argument(
                request.semantic_values(),
                role,
                ty,
            )
        })
    })
}

pub(crate) fn reference_kind<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
) -> Option<bray_symbols::DependencyReferenceKind> {
    if borrow_target_type(request.semantic_values(), ty).is_some() {
        Some(bray_symbols::DependencyReferenceKind::Borrow)
    } else if type_representation(request, ty).is_some_and(is_address) {
        Some(bray_symbols::DependencyReferenceKind::Address)
    } else {
        None
    }
}

/// Field identities of one authoritatively recognized, substituted buffer representation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RawBufferFields {
    pub(crate) element: TypeId,
    pub(crate) pointer: bray_symbols::StructFieldSymbolId,
    pub(crate) capacity: bray_symbols::StructFieldSymbolId,
    pub(crate) initialized: bray_symbols::StructFieldSymbolId,
}

pub(crate) fn raw_buffer_fields<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    ty: TypeId,
) -> Result<Option<RawBufferFields>, CheckerQueryError<C::UpstreamError>> {
    let data = request.semantic_values().type_data(ty);

    let TypeData::Named { definition, substitution } = *data else {
        return Ok(None);
    };

    let Some(element) = request.context().raw_buffer_element(definition, substitution)? else {
        return Ok(None);
    };

    let NamedTypeSymbolId::Struct(structure) = definition else {
        panic!("recognized raw buffer {ty:?} has a struct representation");
    };

    Ok(Some(RawBufferFields {
        element,
        pointer: struct_field(request.context(), structure, "pointer")?,
        capacity: struct_field(request.context(), structure, "capacity")?,
        initialized: struct_field(request.context(), structure, "initialized")?,
    }))
}

/// Resolve a field of an already recognized ordinary struct representation.
pub(crate) fn struct_field<C: CheckerRequestContext + ?Sized>(
    context: &C,
    structure: StructSymbolId,
    name: &str,
) -> Result<bray_symbols::StructFieldSymbolId, CheckerQueryError<C::UpstreamError>> {
    let bray_symbols::MemberLookupResult::Found(bray_symbols::AnySymbolId::StructField(field)) =
        context.lookup_member(structure.into(), name)?
    else {
        panic!("recognized struct {structure:?} requires its {name} field");
    };

    Ok(field)
}

pub(crate) fn type_supports_complete_fixed_layout<C>(
    request: &C,
    ty: TypeId,
) -> Result<bool, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    type_supports_complete_fixed_layout_inner(request, ty, &mut BTreeSet::new())
}

fn type_supports_complete_fixed_layout_inner<C>(
    request: &C,
    ty: TypeId,
    pending: &mut BTreeSet<TypeId>,
) -> Result<bool, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    if !pending.insert(ty) {
        return Ok(false);
    }

    let data = request.semantic_values().type_data(ty);

    let complete = match data {
        TypeData::ExactInteger { .. } => true,
        TypeData::Named { definition, .. } => match type_representation_for_context(request, ty) {
            Some(RepresentationRole::Uninit) => {
                let element = request
                    .available_compiler_known_symbols()
                    .unary_representation_argument(
                        request.semantic_values(),
                        RepresentationRole::Uninit,
                        ty,
                    ).unwrap_or_else(|| panic!("type_supports_complete_fixed_layout_inner requires compiler-known unary type argument, ty: {ty:?}"));

                type_supports_complete_fixed_layout_inner(request, element, pending)?
            }
            Some(_) => true,
            None => {
                let representation = request.declared_type_representation(*definition)?;

                !representation.value().is_incomplete() && representation.value().has_finite_size()
            }
        },
        TypeData::Tuple(elements) => {
            let mut complete = true;

            for element in elements.iter().copied() {
                complete &= type_supports_complete_fixed_layout_inner(request, element, pending)?;
            }

            complete
        }
        TypeData::Array { element, .. } | TypeData::Generator(element) | TypeData::Nullable(element) => {
            type_supports_complete_fixed_layout_inner(request, *element, pending)?
        }
        TypeData::Borrow { .. } | TypeData::OwnedIndirection { .. } | TypeData::Callable(_) => true,
        TypeData::TypeParameter(_)
        | TypeData::ContextualSelf(_)
        | TypeData::TypeValuedMemberProjection { .. }
        | TypeData::Error => true,
        TypeData::FlexibleArray(_) | TypeData::Slice(_) | TypeData::TraitView(_) => false,
    };

    pending.remove(&ty);

    Ok(complete)
}

pub(crate) fn type_supports_flexible_c_layout<C>(
    request: &C,
    ty: TypeId,
) -> Result<bool, CheckerQueryError<C::UpstreamError>>
where
    C: CheckerRequestContext + ?Sized,
{
    let data = request.semantic_values().type_data(ty);

    let TypeData::Named { definition, .. } = data else {
        return Ok(matches!(
            data,
            TypeData::TypeParameter(_)
                | TypeData::ContextualSelf(_)
                | TypeData::TypeValuedMemberProjection { .. }
                | TypeData::Error
        ));
    };

    let representation = request.declared_type_representation(*definition)?;
    let representation = representation.value();

    Ok(representation.layout() == bray_symbols::DeclaredLayoutMode::C
        && !representation.is_incomplete()
        && representation.has_flexible_trailing_member(request.semantic_values()))
}

pub(crate) fn type_representation<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> Option<RepresentationRole>
where
    C: CheckerRequestContext + ?Sized,
{
    type_representation_for_context(request.context(), ty)
}

/// The integers that a type contains.
pub(crate) fn integer_range<C>(request: CheckerUnitView<'_, C>, ty: TypeId) -> Option<Range>
where
    C: CheckerRequestContext + ?Sized,
{
    representation_range(
        type_representation(request, ty)?,
        request.selected_target().machine().pointer_width_bits().get(),
    )
}

/// The integers that a representation contains on a target with pointers of `pointer_bits`.
pub(crate) fn representation_range(representation: RepresentationRole, pointer_bits: u16) -> Option<Range> {
    use bray_compiler_known::IntegerRepresentation as Integer;

    let (signed, width) = match representation.integer_representation()? {
        Integer::Signed(width) => (true, width),
        Integer::Unsigned(width) => (false, width),
        Integer::TargetSigned => (true, pointer_bits),
        Integer::TargetUnsigned => (false, pointer_bits),
    };

    let limit = BigInt::from(1) << usize::from(width - u16::from(signed));

    Some(Range::new(
        if signed {
            -&limit
        } else {
            BigInt::ZERO
        },
        limit - 1,
    ))
}

/// Whether a representation carries an immutable scalar value rather than storage identity.
pub(crate) fn is_scalar(role: RepresentationRole) -> bool {
    role.numeric_kind().is_some() || matches!(role, RepresentationRole::ScalarBool | RepresentationRole::ScalarChar)
}

/// Whether the representation stores an address with independent reached storage.
pub(crate) fn is_address(role: RepresentationRole) -> bool {
    matches!(
        role,
        RepresentationRole::RawPointer | RepresentationRole::FunctionPointer | RepresentationRole::DevicePointer
    )
}

/// Whether the stored datum is scalar data or copied address bits.
pub(crate) fn is_scalar_value(role: RepresentationRole) -> bool {
    is_scalar(role) || is_address(role)
}

pub(crate) fn type_representation_for_context<C>(request: &C, ty: TypeId) -> Option<RepresentationRole>
where
    C: CheckerRequestContext + ?Sized,
{
    request
        .available_compiler_known_symbols()
        .type_representation(request.semantic_values(), ty)
}

/// Returns both representations only for a conversion between built-in integer scalars.
pub fn integer_conversion_representations(
    values: &SemanticValueStore,
    available: &AvailableCompilerKnownSymbols,
    source: TypeId,
    target: TypeId,
) -> Option<(
    bray_compiler_known::IntegerRepresentation,
    bray_compiler_known::IntegerRepresentation,
)> {
    Some((
        available.type_representation(values, source)?.integer_representation()?,
        available.type_representation(values, target)?.integer_representation()?,
    ))
}

pub(crate) fn representation_type<C>(request: CheckerUnitView<'_, C>, role: RepresentationRole) -> TypeId
where
    C: CheckerRequestContext + ?Sized,
{
    representation_type_for_context(request.context(), role)
}

pub fn representation_type_for_context<C>(request: &C, role: RepresentationRole) -> TypeId
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(definition) = request
        .available_compiler_known_symbols()
        .representation_symbol::<StructSymbolId>(role)
    else {
        panic!(
            "A required compiler-known representation is unavailable for the selected target. in representation_type_for_context, role: {:?}",
            role
        );
    };

    intern_named_type(request.semantic_values(), NamedTypeSymbolId::Struct(definition))
}

pub(crate) fn representation_union_type<C>(
    request: CheckerUnitView<'_, C>,
    role: RepresentationRole,
    arguments: impl IntoIterator<Item = TypeId>,
) -> TypeId
where
    C: CheckerRequestContext + ?Sized,
{
    let Some(definition) = request
        .available_compiler_known_symbols()
        .representation_symbol::<UnionSymbolId>(role)
    else {
        panic!(
            "A required compiler-known representation is unavailable for the selected target. in representation_union_type, role: {:?}",
            role
        );
    };

    let Some(symbol) = SymbolProvider::<UnionSymbolId>::symbol(request.symbols(), definition) else {
        panic!(
            "Canonical semantic value construction or lookup failed without an available store cause. in representation_union_type"
        );
    };

    if !symbol.generic_const_parameters().is_empty() {
        panic!(
            "Canonical semantic value construction or lookup failed without an available store cause. in representation_union_type"
        );
    }

    let parameters = symbol
        .generic_type_parameters()
        .iter()
        .copied()
        .map(GenericParameterSymbolId::Type);

    let arguments = arguments.into_iter().map(GenericArgument::Type);

    let Some(owner) = GenericOwnerId::try_new(definition.into()) else {
        panic!(
            "Canonical semantic value construction or lookup failed without an available store cause. in representation_union_type"
        );
    };

    let substitution = GenericSubstitutionData::try_new(owner, parameters, arguments).unwrap_or_else(|error| panic!("Generic substitution construction rejected an exact parameter-to-argument relationship. in representation_union_type: {error:?}"));

    let substitution = request
        .semantic_values()
        .intern_generic_substitution(substitution).unwrap_or_else(|error| panic!("The canonical semantic value store rejected a construction or lookup operation. in representation_union_type: {error:?}"));

    request
        .semantic_values()
        .intern_type(TypeData::Named {
            definition: NamedTypeSymbolId::Union(definition),
            substitution,
        })
        .unwrap_or_else(|error| {
            panic!("representation_union_type must satisfy its checked construction contract: {error:?}")
        })
}

pub(crate) fn named_type<C>(request: CheckerUnitView<'_, C>, definition: NamedTypeSymbolId) -> TypeId
where
    C: CheckerRequestContext + ?Sized,
{
    intern_named_type(request.semantic_values(), definition)
}

pub(crate) fn intern_named_type(values: &SemanticValueStore, definition: NamedTypeSymbolId) -> TypeId {
    values
        .intern_non_generic_named_type(definition)
        .unwrap_or_else(|error| panic!("intern_named_type must satisfy its checked construction contract: {error:?}"))
}

pub(crate) fn union_variant<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    variant: &str,
) -> bray_symbols::UnionVariantSymbolId {
    let key = bray_compiler_known::CompilerKnownDeclarationKey::try_new(variant)
        .expect("union selection uses a compiler-known variant");

    request
        .available_compiler_known_symbols()
        .declaration_symbol(&key)
        .expect("recognized union retains its variant")
}

pub(crate) fn union_payload<C: CheckerRequestContext + ?Sized>(
    request: CheckerUnitView<'_, C>,
    variant: &str,
    field: &str,
) -> (bray_symbols::UnionVariantSymbolId, bray_symbols::UnionPayloadFieldSymbolId) {
    let symbols = request.available_compiler_known_symbols();

    let field = bray_compiler_known::CompilerKnownDeclarationKey::try_new(field)
        .expect("union payload uses a compiler-known payload");

    (
        union_variant(request, variant),
        symbols
            .declaration_symbol(&field)
            .expect("recognized union retains its payload"),
    )
}
