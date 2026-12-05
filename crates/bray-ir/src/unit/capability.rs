/// Authority to construct or rewrite MIR bodies.
///
/// Every builder constructor and body rewrite requires this token. In production code, only
/// `bray-lowering` and the imported executable decoder in `bray-package-interface` obtain it. The
/// readiness audit enforces that owner list, so other crates pass resolved inputs to a lowering
/// service and receive finished MIR.
#[derive(Clone, Copy, Debug)]
pub struct MirConstructionCapability {
    _owner: (),
}

impl MirConstructionCapability {
    /// Obtains construction authority for a listed owner.
    pub const fn obtain() -> Self {
        Self { _owner: () }
    }
}
