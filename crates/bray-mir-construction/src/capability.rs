/// Authority to construct or rewrite MIR bodies.
///
/// Every `bray-ir` builder constructor and body rewrite requires this token. Only crates with a
/// production dependency on this crate can obtain it, and the readiness dependency audit lists
/// them with their reasons. Other crates pass resolved inputs to a lowering service and receive
/// finished MIR. Crates whose tests build MIR take this crate as a development dependency.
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
