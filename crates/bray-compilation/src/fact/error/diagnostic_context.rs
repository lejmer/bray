// rust-style: allow(sibling-module-prefix, reason = "these field helpers serve every diagnostic module of the error tree, not only the binding and cycle diagnostics in diagnostic")
use std::hash::Hash;

use bray_base::StableDigestHasher;
use bray_diagnostics::{DiagnosticFailureField, DiagnosticFailureValue, DiagnosticName, DiagnosticNameSource};
use bray_source::StableRange;

pub(crate) fn key_field(name: &'static str, value: &'static str) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Key(value))
}

pub(crate) fn key_list_field(
    name: &'static str,
    values: impl IntoIterator<Item = &'static str>,
) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::KeyList(values.into_iter().collect()))
}

pub(crate) fn name_field(name: &'static str, value: &impl DiagnosticNameSource) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Name(DiagnosticName::of(value)))
}

pub(crate) fn name_list_field<T: DiagnosticNameSource>(
    name: &'static str,
    values: impl IntoIterator<Item = T>,
) -> DiagnosticFailureField {
    DiagnosticFailureField::new(
        name,
        DiagnosticFailureValue::NameList(values.into_iter().map(|value| DiagnosticName::of(&value)).collect()),
    )
}

pub(crate) fn natural_list_field(name: &'static str, values: impl IntoIterator<Item = u128>) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::NaturalList(values.into_iter().collect()))
}

pub(crate) fn identity_field(name: &'static str, value: &impl Hash) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Identity(identity(value)))
}

/// Names a code generation unit by the identity that all diagnostics give it.
pub(crate) fn codegen_unit_field(name: &'static str, unit: &bray_codegen::CodegenUnitKey) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Identity(unit.content_identity()))
}

pub(crate) fn identity(value: &impl Hash) -> [u8; 32] {
    let mut hasher = StableDigestHasher::new();

    value.hash(&mut hasher);

    hasher.finalize()
}

pub(crate) fn identity_list_field<'a, T: Hash + 'a>(
    name: &'static str,
    values: impl IntoIterator<Item = &'a T>,
) -> DiagnosticFailureField {
    DiagnosticFailureField::new(
        name,
        DiagnosticFailureValue::IdentityList(values.into_iter().map(identity).collect::<Vec<_>>().into_boxed_slice()),
    )
}

pub(crate) fn path_field(name: &'static str, value: &std::path::Path) -> DiagnosticFailureField {
    DiagnosticFailureField::new(
        name,
        // Diagnostic fields own paths beyond the query-key borrow.
        DiagnosticFailureValue::Path(value.to_path_buf()),
    )
}

pub(crate) fn natural_field(name: &'static str, value: usize) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Natural(natural(value)))
}

pub(crate) fn natural(value: usize) -> u128 {
    u128::try_from(value).unwrap_or_else(|_| panic!("platform counts fit in u128"))
}

pub(crate) fn count_field(name: &'static str, value: u64) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Count(value))
}

/// Names a place in a source by the region and the offset of its start and its end.
pub(crate) fn range_field(name: &'static str, range: StableRange) -> DiagnosticFailureField {
    let positions = [range.start(), range.end()];

    natural_list_field(
        name,
        positions
            .into_iter()
            .flat_map(|position| [position.region(), position.offset()].map(u128::from)),
    )
}

pub(crate) fn boolean_field(name: &'static str, value: bool) -> DiagnosticFailureField {
    DiagnosticFailureField::new(name, DiagnosticFailureValue::Boolean(value))
}

pub(crate) const fn target_endianness(value: bray_target::Endianness) -> &'static str {
    match value {
        bray_target::Endianness::Little => "little",
        bray_target::Endianness::Big => "big",
    }
}

pub(crate) const fn product_kind(value: bray_symbols::ProductKind) -> &'static str {
    match value {
        bray_symbols::ProductKind::Executable => "executable",
        bray_symbols::ProductKind::Library => "library",
        bray_symbols::ProductKind::Test => "test",
    }
}

pub(crate) const fn constant_value_kind(kind: &bray_symbols::ConstantValueKind) -> &'static str {
    use bray_symbols::ConstantValueKind as Kind;

    match kind {
        Kind::Error => "error",
        Kind::Boolean(_) => "boolean",
        Kind::Character(_) => "character",
        Kind::Integer(_) => "integer",
        Kind::Real(_) => "real",
        Kind::Complex { .. } => "complex",
        Kind::String(_) => "string",
        Kind::StaticAddress(_) => "static_address",
        Kind::NullPointer => "null_pointer",
        Kind::Borrowed(_) => "borrowed",
        Kind::Place { .. } => "place",
        Kind::Callable(_) => "callable",
        Kind::Unit => "unit",
        Kind::NullableAbsent => "nullable_absent",
        Kind::NullablePresent(_) => "nullable_present",
        Kind::Tuple(_) => "tuple",
        Kind::Array(_) => "array",
        Kind::Product(_) => "product",
        Kind::Union { .. } => "union",
    }
}

pub(crate) fn push_symbol(
    context: &mut Vec<DiagnosticFailureField>,
    kind_name: &'static str,
    identity_name: &'static str,
    symbol: bray_symbols::AnySymbolId,
) {
    context.push(key_field(kind_name, symbol.kind().as_str()));

    context.push(count_field(identity_name, u64::from(symbol.symbol_id().raw())));
}
