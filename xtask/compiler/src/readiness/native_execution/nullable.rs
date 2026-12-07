use std::path::Path;

use bray_target::NativeTarget;

use super::fixtures::NULLABLE_STATE_FIXTURE;
use super::repeatable::audit_repeatable_fixture;
use super::core::NativeAuditTarget;

pub(super) fn audit_nullable_state_queries(native: NativeAuditTarget<'_>) -> Result<(), String> {
    audit_repeatable_fixture(
        native,
        "bray-native-nullable-state-",
        NULLABLE_STATE_FIXTURE,
        0,
        "nullable state queries",
        &[],
    )
}
