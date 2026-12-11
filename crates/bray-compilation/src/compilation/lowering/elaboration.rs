use std::sync::Arc;

use bray_bound_tree::StorageCleanupType;
use bray_checker::body::{BodyFacts, BodyTerms, CleanupTypes, Obligations, cleanup_plan};
use bray_compiler_known::RepresentationRole;
use bray_ir::{MirProjection, MirUnit};
use bray_symbols::{NamedTypeSymbolId, StructSymbolId, TypeId};

use super::super::Compilation;
use crate::fact::FactQueryError;

impl Compilation {
    /// Replaces the cleanup candidates of a lowered body with the cleanup that the body check decides.
    pub(super) fn elaborate_lowered_cleanup(
        &self,
        mir: MirUnit,
        cleanup_types: &[StorageCleanupType],
    ) -> Result<MirUnit, FactQueryError> {
        if mir.cleanup_candidates().is_empty() {
            return Ok(mir);
        }

        let constants = self.semantic_value_store()?;
        let facts = BodyFacts::new(&mir);
        let terms = BodyTerms::new(&mir, &facts, constants);
        let obligations = Obligations::new(&mir, &facts, &terms, constants, &|_| Arc::new([]));

        let parts = |ty: TypeId| -> Vec<MirProjection> {
            cleanup_types
                .iter()
                .find(|shape| shape.ty() == ty)
                .map(bray_lowering::elaborated_cleanup_parts)
                .unwrap_or_default()
        };

        let types = CleanupTypes { finalizer: &|_| None, parts: &parts };

        let plan = cleanup_plan(&mir, &facts, &obligations, &types).map_err(FactQueryError::SemanticValueStore)?;

        let flag = self
            .available_compiler_known_symbols()
            .representation_symbol::<StructSymbolId>(RepresentationRole::ScalarBool)
            .expect("lowered bodies with cleanup have the compiler-known boolean");

        let flag = constants
            .intern_non_generic_named_type(NamedTypeSymbolId::Struct(flag))
            .map_err(FactQueryError::SemanticValueStore)?;

        bray_lowering::elaborate_cleanup(&mir, &plan, flag).map_err(FactQueryError::MirCapacity)
    }
}
