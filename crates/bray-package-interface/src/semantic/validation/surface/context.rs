use crate::{InterfaceSectionTag, InterfaceSemanticRecordKind, InterfaceValidationContext, InterfaceValidationError};

pub(super) fn semantic_record_error(
    error: InterfaceValidationError,
    kind: InterfaceSemanticRecordKind,
    index: usize,
) -> InterfaceValidationError {
    with_context(
        error,
        InterfaceValidationContext::SemanticRecord { kind, index: super::super::saturating_u64(index) },
    )
}

/// Names the record a semantic validation failure concerns, unless the failure already names a narrower one.
pub(in crate::semantic::validation) fn with_context(
    error: InterfaceValidationError,
    context: InterfaceValidationContext,
) -> InterfaceValidationError {
    match error {
        InterfaceValidationError::Malformed {
            context: InterfaceValidationContext::Section(InterfaceSectionTag::SemanticRecordDirectory),
            cause,
        } => InterfaceValidationError::Malformed { context, cause },
        error => error,
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        InterfaceMalformedCause, InterfaceSemanticRecordKind, InterfaceValidationContext, InterfaceValidationError,
        InterfaceValidationField,
    };

    #[test]
    fn semantic_validation_failure_retains_record_kind_and_index() {
        let error = crate::semantic::codec::malformed(InterfaceMalformedCause::Missing {
            field: InterfaceValidationField::Reference,
        });

        assert_eq!(
            super::semantic_record_error(error, InterfaceSemanticRecordKind::CallableSignature, 7,),
            InterfaceValidationError::Malformed {
                context: InterfaceValidationContext::SemanticRecord {
                    kind: InterfaceSemanticRecordKind::CallableSignature,
                    index: 7,
                },
                cause: InterfaceMalformedCause::Missing { field: InterfaceValidationField::Reference },
            }
        );
    }
}
