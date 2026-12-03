use super::InterfaceIds;

/// Durable semantic type representation independent of compilation-local IDs.
pub type InterfaceType = bray_symbols::TypeData<InterfaceIds>;

#[cfg(test)]
mod tests {
    use super::InterfaceType;

    #[test]
    fn type_records_do_not_inline_callable_behavior_tables() {
        assert!(std::mem::size_of::<InterfaceType>() <= 64);
    }
}
