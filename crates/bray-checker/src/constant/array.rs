pub(crate) fn known_array_length(values: &bray_symbols::SemanticValueStore, ty: bray_symbols::TypeId) -> Option<usize> {
    let data = values.type_data(ty);

    let bray_symbols::TypeData::Array { length, .. } = data else {
        return None;
    };

    match values.constant_term_data(*length) {
        bray_symbols::ConstantTermData::IntegerLiteral { value, .. } => super::integer_to_usize(value),
        bray_symbols::ConstantTermData::Value(value) => {
            let value = values.constant_value_data(*value);

            let bray_symbols::ConstantValueKind::Integer(value) = value.kind() else {
                return None;
            };

            super::integer_to_usize(value)
        }
        _ => None,
    }
}

pub(super) fn slice_elements<T>(elements: &[T], lower: Option<usize>, upper: Option<usize>) -> Option<&[T]> {
    elements.get(lower.unwrap_or(0)..upper.unwrap_or(elements.len()))
}
